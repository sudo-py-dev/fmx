//! The egui front end: tool sidebar, task editor, and job queue.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, ComboBox, CornerRadius, DragValue, Id, Key, KeyboardShortcut, Label, Margin,
    Modifiers, RichText, ScrollArea, Slider, Stroke, StrokeKind, TextEdit,
};

use crate::art;
use crate::capture;
use crate::catalog::{
    self, AudioFormat, Category, ImageFormat, InputArity, InputKind, Tool, VideoFormat,
};
use crate::diagnostics;
use crate::dir;
use crate::disc;
use crate::docs;
use crate::download;
use crate::exec;
use crate::externals::{External, Toolbox};
use crate::ffmpeg;
use crate::i18n::{self, tr, trf};
use crate::icons;
use crate::instance;
use crate::jobs::{self, JobSpec, OutputAllocator, Selection, plan_jobs};
use crate::leaving::{self, Leaving};
use crate::options::{
    self, Channels, Corner, DownloadKind, Edit, FrameMode, HwAccel, MixLayout, Options, Quality,
    Rect, Resolution, Rotation, SlideTransition,
};
use crate::picker;
use crate::preview::{Mode as PreviewMode, Preview};
use crate::process::spawn_detached;
use crate::queue::{Job, JobId, JobState, Notifier, Queue};
use crate::settings::{self, MAX_PARALLEL_JOBS, STORAGE_KEY, Settings};
use crate::shell;
use crate::sound;
use crate::theme::{self, MOTION, ThemeChoice};
use crate::update;
use crate::widgets::{self, Kind, Size, ToastKind, Toasts};

const ADD_FILES: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::O);
const ENQUEUE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Enter);
const FIND_TOOLS: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::F);
/// FMX's GitHub page, for the links in Settings → About.
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const SIDEBAR_WIDTH: f32 = 230.0;
/// Below this window width the sidebar shrinks to a rail of icons.
const RAIL_BELOW: f32 = 900.0;
const RAIL_WIDTH: f32 = 64.0;
/// The height of the header bar's row, matched by the sidebar's title row.
const HEADER_HEIGHT: f32 = 30.0;
const QUEUE_HEIGHT: f32 = 180.0;
const PROGRESS_WIDTH: f32 = 220.0;
/// The task editor's content is kept to a usable width on very wide windows.
const EDITOR_MAX_WIDTH: f32 = 1320.0;
/// Below this width the editor stacks its two panels and scrolls.
const TWO_COLUMN_MIN_WIDTH: f32 = 760.0;
/// Short editors scroll rather than squeezing controls into fixed-height cards.
const PANEL_MIN_HEIGHT: f32 = 320.0;
/// The least height the collage canvas and inspector get before the page scrolls.
const COLLAGE_MIN_HEIGHT: f32 = 320.0;
const PANEL_GAP: f32 = 14.0;
/// Share of the width the file panel gets, beside settings or a video preview.
const FILES_SHARE: f32 = 0.46;
const FILES_SHARE_BESIDE_PREVIEW: f32 = 0.34;
/// The narrowest the files column gets, so its add buttons fit on one row
/// in every language instead of pushing the settings column off screen.
const FILES_MIN_WIDTH: f32 = 330.0;
const MIN_DROP_HEIGHT: f32 = 120.0;
/// Sizes used when the panels are stacked on narrow windows.
const STACKED_DROP_HEIGHT: f32 = 170.0;
/// Two or three rows: the list scrolls inside, so the settings below stay near.
const STACKED_LIST_HEIGHT: f32 = 140.0;
const _: () = assert!(STACKED_LIST_HEIGHT <= 160.0);
const STACKED_PREVIEW_HEIGHT: f32 = 320.0;
/// Room left under the inline video for its timeline and controls; the
/// options below it scroll into view.
const PREVIEW_RESERVE_CLIP: f32 = 190.0;
const PREVIEW_RESERVE_AREA: f32 = 160.0;
const MIN_PREVIEW_HEIGHT: f32 = 200.0;
/// How long typing must pause before a pasted link is looked up.
const LINK_LOOKUP_DELAY: Duration = Duration::from_millis(700);
const THUMBNAIL_WIDTH: f32 = 200.0;
const FILE_TILE: f32 = 32.0;
/// Only this many files of one batch are probed for their length.
const MAX_PROBED_FILES: usize = 200;
/// The widest the editor's presets menu grows; longer names end in "…".
const PRESET_MENU_WIDTH: f32 = 320.0;
/// How many extensions the drop zone lists before "…".
const SHOWN_EXTENSIONS: usize = 10;
const SHUTDOWN_DELAY: Duration = Duration::from_secs(60);
const SETTINGS_WIDTH: f32 = 820.0;
const SETTINGS_HEIGHT: f32 = 540.0;
const SETTINGS_NAV_WIDTH: f32 = 190.0;
/// Below this width, settings use a section picker instead of a sidebar.
const SETTINGS_COMPACT_WIDTH: f32 = 600.0;
/// Space kept free around the Settings window on small screens.
const SETTINGS_SCREEN_MARGIN: f32 = 80.0;
/// Task-list files larger than this are refused.
const MAX_TASK_LIST_BYTES: u64 = 10 << 20;
/// How often the added files are looked up on the disk again.
const FILE_CHECK_EVERY: Duration = Duration::from_secs(1);
/// The names of the dialogs for task lists.
const SAVE_LIST: &str = "save_task_list";
const LOAD_LIST: &str = "load_task_list";
/// Folder scans stop after this many files.
const MAX_SCAN_FILES: usize = 10_000;
/// The dialogs that choose a file for the edit of the added files.
const SUBTITLE: &str = "subtitle";
const WATERMARK: &str = "watermark";
/// Frames a `--self-test` run draws before closing.
const SELF_TEST_FRAMES: u32 = 30;
/// Progress below this is too early to estimate time left.
const MIN_PROGRESS_FOR_ETA: f32 = 0.03;

/// What a pasted link points to, fetched with yt-dlp before downloading.
struct LinkPreview {
    url: String,
    playlist: bool,
    cookies_file: String,
    state: LinkState,
    thumbnail: Option<egui::TextureHandle>,
    thumbnail_rx: Option<mpsc::Receiver<Result<image::RgbaImage, String>>>,
}

enum LinkState {
    Loading(mpsc::Receiver<Result<download::LinkInfo, String>>),
    Ready(download::LinkInfo),
    Failed(String),
}

/// Where FMX is with its own updates.
enum UpdateState {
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
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// A section of the Settings window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsTab {
    General,
    Queue,
    Updates,
    Programs,
    About,
}

impl SettingsTab {
    const ALL: [Self; 5] = [
        Self::General,
        Self::Queue,
        Self::Updates,
        Self::Programs,
        Self::About,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::General => tr("settings.section_general_title"),
            Self::Queue => tr("settings.section_queue_title"),
            Self::Updates => tr("settings.section_updates_title"),
            Self::Programs => tr("settings.section_programs_title"),
            Self::About => tr("settings.section_about_title"),
        }
    }

    fn art(self) -> art::Art {
        let (glyph, hue) = match self {
            Self::General => (art::glyph::SLIDERS, art::hue::BLUE),
            Self::Queue => (art::glyph::STACK, art::hue::VIOLET),
            Self::Updates => (art::glyph::DOWNLOAD, art::hue::GREEN),
            Self::Programs => (art::glyph::WRENCH, art::hue::AMBER),
            Self::About => (art::glyph::INFO, art::hue::SLATE),
        };
        art::Art { glyph, hue }
    }
}

/// The name box for saving the open tool as a preset, or renaming one.
struct PresetDialog {
    /// The preset being renamed; `None` saves a new one.
    id: Option<u32>,
    name: String,
}

/// The Configure Preset box for one image format.
struct ImagePresetDialog {
    format: ImageFormat,
    preset: options::ImageFormatPreset,
    /// The format already had a preset, so it can be removed.
    existed: bool,
}

/// What happens once the whole queue has finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AfterDone {
    Nothing,
    OpenFolder,
    Shutdown,
}

impl AfterDone {
    const ALL: [Self; 3] = [Self::Nothing, Self::OpenFolder, Self::Shutdown];

    fn label(self) -> &'static str {
        match self {
            Self::Nothing => tr("after.nothing"),
            Self::OpenFolder => tr("after.open_folder"),
            Self::Shutdown => tr("after.shutdown"),
        }
    }
}

pub struct FmxApp {
    settings: Settings,
    queue: Queue,
    toolbox: Toolbox,
    tool: Tool,
    files: Vec<PathBuf>,
    /// The first added file that is gone, as of the last look at the disk.
    missing_file: Option<PathBuf>,
    /// When the disk was last asked, and how many files there were.
    files_checked: Option<(Instant, usize)>,
    /// Changes when files of an open dialog are no longer wanted.
    input_generation: u64,
    url: String,
    toasts: Toasts,
    /// The last title sent to the operating system window.
    os_title: String,
    /// The stored settings text when it could not be read. While it is set,
    /// nothing is saved over the original.
    unreadable_settings: Option<String>,
    reset_settings_toast: Option<u64>,
    shortcut_result: Option<std::sync::mpsc::Receiver<std::io::Result<std::path::PathBuf>>>,
    show_settings: bool,
    settings_tab: SettingsTab,
    media_info: Option<MediaInfoDialog>,
    media_inspector: Option<MediaInfoDialog>,
    inspected_path: Option<PathBuf>,
    preview: Option<Preview>,
    /// The category shown in the tool grid.
    category: Category,
    show_favorites: bool,
    preset_dialog: Option<PresetDialog>,
    /// Presets deleted while their toast's Undo is up: the Undo id, where
    /// each was, and the preset.
    deleted_presets: Vec<(u64, usize, settings::Preset)>,
    image_preset_dialog: Option<ImagePresetDialog>,
    /// Whether the selected tool's editor is open (otherwise the tool grid shows).
    in_editor: bool,
    search: String,
    reset_tool_scroll: bool,
    /// Put the keyboard in the web-address box on the next frame.
    focus_url: bool,
    /// When the web address last changed, to wait for typing to pause.
    url_edited: Option<Instant>,
    link: Option<LinkPreview>,
    collage_editor: crate::collage_editor::CollageEditor,
    /// What the screen recorder can capture, found in the background when
    /// the recorder first opens.
    capture_devices: Option<capture::Devices>,
    capture_rx: Option<mpsc::Receiver<capture::Devices>>,
    /// The computer's disc drives, found in the background when needed.
    drives: Option<Vec<disc::Drive>>,
    drives_rx: Option<mpsc::Receiver<Vec<disc::Drive>>>,
    /// The drive is typed in rather than picked from the list.
    other_drive: bool,
    /// Moments typed for Extract Frames, before they are added.
    frame_times_text: String,
    /// The typed moment that could not be read, if any.
    frame_times_error: Option<String>,
    /// Which added file the inline preview (Trim, Crop, Remove logo) shows.
    preview_index: usize,
    /// Size and length of added files, for the file list.
    details: HashMap<PathBuf, FileDetails>,
    probe_tx: mpsc::Sender<(u64, PathBuf, Option<crate::probe::MediaInfo>)>,
    probe_rx: mpsc::Receiver<(u64, PathBuf, Option<crate::probe::MediaInfo>)>,
    probe_generation: u64,
    tag_editor: tag_editor::TagEditor,
    after_done: AfterDone,
    /// The theme last given to the window frame.
    window_theme: Option<egui::Theme>,
    was_busy: bool,
    /// Jobs done before the queue last started, so only this run's count.
    done_before_run: usize,
    /// "Stop all" was pressed in this run: no sound, notice or shutdown after it.
    run_stopped: bool,
    shutdown_at: Option<Instant>,
    notifier: Notifier,
    update: UpdateState,
    /// Debug logging, as switched in Settings (see `diagnostics`).
    debug_logging: bool,
    /// Frames left before a `--self-test` run closes itself.
    self_test_frames: Option<u32>,
    /// Keep the screenshot's simulated download open until the app is dropped.
    #[cfg(debug_assertions)]
    screenshot_download_tx: Option<mpsc::Sender<Result<update::Installed, String>>>,
    /// Requests from later starts of FMX (see `instance`).
    requests: Option<mpsc::Receiver<instance::Request>>,
    /// The right-click menu, as switched in Settings (see `shell`).
    shell_menu: bool,
    /// Current page of the first-run guide; also opened from Settings.
    welcome_step: Option<usize>,
    /// Whether the welcome guide's last page adds the right-click menu, while
    /// that page still offers it (on the first start only).
    welcome_shell_offer: Option<bool>,
    /// FMX was told to close or update and waits for the answer (see `leaving`).
    leaving: Option<Leaving>,
    /// Closing was confirmed, or there is nothing left to ask.
    may_close: bool,
}

/// How FMX was started.
pub struct Launch {
    /// What the command line asked for.
    pub request: instance::Request,
    /// Close the window once a few frames were drawn (`--self-test`).
    pub self_test: bool,
    /// This is the one running FMX; later starts hand their requests to it.
    pub single_instance: bool,
}

impl FmxApp {
    pub fn new(cc: &eframe::CreationContext<'_>, launch: Launch) -> Self {
        let Launch {
            request,
            self_test,
            single_instance,
        } = launch;
        icons::install(&cc.egui_ctx);
        let decoded: Option<Settings> = cc.storage.and_then(|s| eframe::get_value(s, STORAGE_KEY));
        let unreadable_settings = settings::unreadable_entry(
            cc.storage.and_then(|s| s.get_string(STORAGE_KEY)),
            decoded.as_ref(),
        );
        let mut settings: Settings = decoded.unwrap_or_default();
        settings.sanitize();
        #[cfg(target_os = "linux")]
        theme::watch_desktop_theme(&cc.egui_ctx);
        // Clip/crop/subtitle edits belong to one batch, not to the next session.
        settings.options.edit = Edit::default();
        settings.options.media_tools.title.clear();
        settings.options.media_tools.artist.clear();
        settings.options.media_tools.album.clear();
        settings.options.media_tools.cover = None;
        settings.options.media_tools.remove_cover = false;
        settings.options.media_tools.tag_write = [false; 3];
        settings.options.media_tools.extra_tags.clear();
        settings.options.media_tools.tag_scopes = [crate::tagging::TagScope::File; 3];
        settings.options.media_tools.tag_explicit = false;
        // FMX_LANG (applied in main) wins unless a language was chosen in Settings.
        if settings.language.is_some() || std::env::var_os("FMX_LANG").is_none() {
            i18n::set_language(settings.language.as_deref());
        }
        theme::apply(&cc.egui_ctx, settings.theme, settings.reduce_motion);
        let ctx = cc.egui_ctx.clone();
        let toolbox = Toolbox::detect(settings.ffmpeg_path.as_deref());
        if toolbox.get(External::Ffmpeg).is_none() {
            tracing::warn!("ffmpeg not found; media tools are disabled");
        }
        let (probe_tx, probe_rx) = mpsc::channel();
        let mut app = Self {
            tool: settings.last_tool,
            queue: Queue::new(),
            toolbox,
            files: Vec::new(),
            missing_file: None,
            files_checked: None,
            input_generation: 0,
            url: String::new(),
            toasts: Toasts::default(),
            os_title: String::new(),
            unreadable_settings,
            reset_settings_toast: None,
            shortcut_result: None,
            show_settings: false,
            settings_tab: SettingsTab::General,
            media_info: None,
            media_inspector: None,
            inspected_path: None,
            preview: None,
            category: settings.last_tool.category(),
            show_favorites: !settings.favorite_tools.is_empty() || !settings.presets.is_empty(),
            preset_dialog: None,
            deleted_presets: Vec::new(),
            image_preset_dialog: None,
            in_editor: false,
            search: String::new(),
            reset_tool_scroll: false,
            focus_url: false,
            url_edited: None,
            link: None,
            collage_editor: Default::default(),
            capture_devices: None,
            capture_rx: None,
            drives: None,
            drives_rx: None,
            other_drive: false,
            frame_times_text: String::new(),
            frame_times_error: None,
            preview_index: 0,
            details: HashMap::new(),
            probe_generation: 0,
            tag_editor: tag_editor::TagEditor::default(),
            probe_tx,
            probe_rx,
            after_done: AfterDone::Nothing,
            window_theme: None,
            was_busy: false,
            done_before_run: 0,
            run_stopped: false,
            shutdown_at: None,
            notifier: Arc::new(move || ctx.request_repaint()),
            update: UpdateState::Idle,
            debug_logging: diagnostics::debug_enabled(),
            self_test_frames: None,
            #[cfg(debug_assertions)]
            screenshot_download_tx: None,
            requests: None,
            shell_menu: shell::is_registered(),
            welcome_step: (!settings.welcome_seen && !self_test).then_some(0),
            welcome_shell_offer: None,
            leaving: None,
            may_close: false,
            settings,
        };
        let due = now_secs().saturating_sub(app.settings.last_update_check)
            >= update::CHECK_INTERVAL_SECS;
        if self_test {
            app.self_test_frames = Some(SELF_TEST_FRAMES);
        } else {
            if app.settings.check_updates && due {
                app.start_update_check(&cc.egui_ctx, false);
            }
            if app.unreadable_settings.is_some() {
                tracing::warn!("saved settings could not be read; keeping the original");
                app.reset_settings_toast = Some(app.toasts.push_action(
                    ToastKind::Error,
                    tr("settings.unreadable"),
                    tr("settings.reset_unreadable"),
                ));
            }
            if let Some(report) = diagnostics::take_unseen_crash() {
                tracing::info!(report = %report.display(), "the last run crashed");
                app.toasts.push(ToastKind::Error, tr("crash.last_time"));
            }
        }
        #[cfg(debug_assertions)]
        {
            if let Ok(query) = std::env::var("FMX_SCREENSHOT_SEARCH") {
                app.search = query;
            }
            if let Ok(step) = std::env::var("FMX_SCREENSHOT_WELCOME") {
                app.welcome_step = Some(step.parse::<usize>().unwrap_or(0).min(2));
            }
            if let Some(downloaded) = crate::devshot::wants_update() {
                let release = update::Release::sample();
                app.update = match downloaded {
                    None => UpdateState::Available(release),
                    Some(fraction) => {
                        let (tx, rx) = mpsc::channel();
                        app.screenshot_download_tx = Some(tx);
                        UpdateState::Downloading {
                            release,
                            progress: Arc::new(AtomicU32::new(fraction.to_bits())),
                            cancel: Arc::new(AtomicBool::new(false)),
                            rx,
                        }
                    }
                };
                app.settings_tab = SettingsTab::Updates;
            }
            if let Some(tool) = crate::devshot::wants_tool() {
                app.select_tool(tool);
            }
            if crate::devshot::wants_menu("undo_toast") {
                app.toasts.push_action(
                    ToastKind::Success,
                    trf("preset.deleted", &[("name", &"Compress for email")]),
                    tr("action.undo"),
                );
            }
            if crate::devshot::wants_menu("leaving") {
                app.leaving = Some(Leaving::Close);
            }
            if crate::devshot::wants_menu("save_preset") {
                app.preset_dialog = Some(PresetDialog {
                    id: None,
                    name: app.tool_title(),
                });
            }
            if crate::devshot::wants_menu("image_preset")
                && let Tool::ToImage(format) = app.tool
            {
                app.welcome_step = None;
                app.open_image_preset(format);
            }
            if let Some(section) = crate::devshot::wants_settings() {
                app.show_settings = true;
                app.settings_tab = match section.as_str() {
                    "queue" => SettingsTab::Queue,
                    "updates" => SettingsTab::Updates,
                    "programs" => SettingsTab::Programs,
                    "about" => SettingsTab::About,
                    _ => app.settings_tab,
                };
            }
        }
        if !self_test && shell::supported() {
            app.setup_shell_menu();
        }
        if single_instance {
            app.requests = Some(instance::watch(cc.egui_ctx.clone()));
            // Through the inbox, so it joins the rest of a multi-file selection.
            if request != instance::Request::Focus
                && let Err(e) = instance::forward(&request).map(drop)
            {
                tracing::warn!(error = %e, "could not queue the start request");
                app.handle_request(&cc.egui_ctx, request);
            }
        } else {
            app.handle_request(&cc.egui_ctx, request);
        }
        #[cfg(debug_assertions)]
        if crate::devshot::wants_enqueue() && app.can_enqueue() {
            app.enqueue(&cc.egui_ctx);
            if crate::devshot::wants_running() && app.tool == Tool::Record {
                // The longest recorder detail: time, size and the frame warning.
                let detail = trf(
                    "record.recording",
                    &[("time", &"12:34"), ("size", &"812.4 MB")],
                );
                let detail = format!("{detail} · {}", tr("record.dropping_frames"));
                app.queue.pretend_running(0, None, Some(detail));
            } else if crate::devshot::wants_running() {
                // A download's own detail line, and a step of unknown length.
                let done = trf(
                    "download.progress_of",
                    &[("done", &"3.1 MB"), ("total", &"7.8 MB")],
                );
                let left = trf("download.left", &[("time", &"0:08")]);
                let detail = format!("{done} · 551.9 KB/s · {left}");
                app.queue.pretend_running(0, Some(0.42), Some(detail));
                app.queue
                    .pretend_running(1, None, Some(tr("download.step_merge").to_owned()));
            }
        }
        app
    }

    /// Acts on a start of FMX: this one's command line, or a later one's.
    fn handle_request(&mut self, ctx: &egui::Context, request: instance::Request) {
        tracing::info!(?request, "request");
        match request {
            instance::Request::Focus => {}
            instance::Request::Tool { tool, files } => {
                self.select_tool(tool);
                self.add_files(files);
            }
            instance::Request::Open(files) => {
                // Pick a tool for the files when the current one doesn't take them.
                if let Some(tool) = files
                    .first()
                    .filter(|f| !self.accepts(f))
                    .and_then(|f| shell::default_tool(f))
                {
                    self.select_tool(tool);
                }
                self.add_files(files);
                self.in_editor = !self.files.is_empty();
            }
            instance::Request::Convert { target, files } => {
                // No clip, crop or watermark: those were set for some other files.
                let options = Options {
                    edit: Edit::default(),
                    ..self.settings.options.clone()
                };
                self.quick_convert(files, &options, |file| shell::tool_for(&target, file));
            }
            instance::Request::Preset { id, files } => self.run_preset(id, files),
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// Runs a saved preset on `files` (see `quick_convert`).
    fn run_preset(&mut self, id: u32, files: Vec<PathBuf>) {
        let Some(preset) = self.settings.preset(id).cloned() else {
            self.toasts.push(ToastKind::Error, tr("preset.missing"));
            return;
        };
        // Format presets are app-wide, not part of a saved preset.
        let options = Options {
            image_presets: self.settings.options.image_presets.clone(),
            ..preset.options
        };
        self.quick_convert(files, &options, |file| {
            preset_takes(preset.tool, file).then_some(preset.tool)
        });
    }

    /// A right-click conversion: queues each of `files` with the tool `tool_for`
    /// picks for it and `options`, and starts at once, leaving whatever is
    /// open in the editor alone.
    fn quick_convert(
        &mut self,
        files: Vec<PathBuf>,
        options: &Options,
        tool_for: impl Fn(&Path) -> Option<Tool>,
    ) {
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
        let mut claimed: HashSet<PathBuf> = self.queue.claimed_outputs().cloned().collect();
        let mut queued = 0usize;
        for (tool, files) in by_tool {
            if let Some(reason) = self.unavailable_reason(tool) {
                self.toasts.push(ToastKind::Error, reason);
                continue;
            }
            let selection = Selection {
                tool,
                files: &files,
                url: "",
                output_dir: self.settings.output_dir.as_deref(),
                options,
            };
            match plan_jobs(&selection, &mut claimed) {
                Ok(specs) => {
                    queued += specs.len();
                    for spec in specs {
                        self.queue.push_titled(spec, None);
                    }
                }
                Err(e) => self.toasts.push(ToastKind::Error, e.to_string()),
            }
        }
        // The queue shows the new jobs; no notice needed.
        if queued > 0 {
            self.queue.is_running = true;
        }
        if skipped > 0 {
            self.toasts.push(
                ToastKind::Error,
                trf("notice.skipped", &[("count", &skipped)]),
            );
        }
    }

    /// Keeps the right-click menu pointing at this FMX in its language. In the
    /// background: `reg.exe` takes a moment. FMX never adds the menu unasked:
    /// on the first start the welcome guide offers it, otherwise it is in
    /// Settings. On Windows the installer asks instead (or Settings, for the zip).
    fn setup_shell_menu(&mut self) {
        let first_time = !self.settings.shell_menu_setup && !cfg!(windows);
        if first_time && self.welcome_step.is_some() {
            // Decided on the guide's last page; see `welcome_window`.
            self.welcome_shell_offer = Some(true);
            return;
        }
        self.settings.shell_menu_setup = true;
        if first_time {
            return;
        }
        let presets = self.settings.presets.clone();
        shell::refresh_in_background(presets);
    }

    /// Lists the presets in the right-click menu, if it is on.
    fn presets_changed(&mut self) {
        if self.settings.presets.is_empty() && self.settings.favorite_tools.is_empty() {
            self.show_favorites = false;
        }
        if shell::supported() {
            let presets = self.settings.presets.clone();
            shell::refresh_in_background(presets);
        }
    }

    /// Does what a toast's button stands for.
    fn toast_action(&mut self, id: u64) {
        if self.reset_settings_toast == Some(id) {
            self.reset_settings_toast = None;
            self.unreadable_settings = None;
            return;
        }
        if let Some(i) = self
            .deleted_presets
            .iter()
            .position(|(undo, ..)| *undo == id)
        {
            let (_, index, preset) = self.deleted_presets.remove(i);
            self.settings.restore_preset(index, preset);
            self.presets_changed();
        }
    }

    /// Opens a preset's tool with its settings, or runs it at once on the files
    /// already added when they all fit it.
    fn use_preset(&mut self, id: u32) {
        let Some(preset) = self.settings.preset(id).cloned() else {
            return;
        };
        let files_fit =
            !self.files.is_empty() && self.files.iter().all(|f| preset_takes(preset.tool, f));
        if files_fit {
            let files = std::mem::take(&mut self.files);
            self.run_preset(id, files);
            self.in_editor = false;
            return;
        }
        self.open_preset(id);
    }

    /// Opens a preset's tool with its settings, without running it.
    fn open_preset(&mut self, id: u32) {
        let Some(preset) = self.settings.preset(id).cloned() else {
            return;
        };
        self.select_tool(preset.tool);
        let edit = std::mem::take(&mut self.settings.options.edit);
        let photos = std::mem::take(&mut self.settings.options.collage_photos);
        let image_presets = std::mem::take(&mut self.settings.options.image_presets);
        self.settings.options = Options {
            edit,
            collage_photos: photos,
            image_presets,
            ..preset.options
        };
    }

    fn select_tool(&mut self, tool: Tool) {
        if tool.input_kind() != self.tool.input_kind() {
            self.files.clear();
        }
        if tool != self.tool {
            self.invalidate_input_picker();
            self.preview = None;
            self.preview_index = 0;
        }
        self.tool = tool;
        self.settings.last_tool = tool;
        self.category = tool.category();
        self.in_editor = true;
        self.focus_url = tool.input_kind() == InputKind::Url;
    }

    /// Favorite and desktop shortcut actions shared by every tool card and editor.
    fn tool_menu(&mut self, ui: &mut egui::Ui, tool: Tool, card: Option<egui::Rect>) -> bool {
        let more = widgets::actions_button(ui, tr("shortcut.actions"), card);
        let popup = card_menu(&more).show(|ui| {
            dir::menu(ui, |ui| {
                let favorite = self.settings.favorite_tools.contains(&tool);
                if ui
                    .button(icons::label(
                        icons::STAR,
                        tr(if favorite {
                            "favorites.remove"
                        } else {
                            "favorites.add"
                        }),
                    ))
                    .clicked()
                {
                    self.settings.toggle_favorite(tool);
                    if self.settings.favorite_tools.is_empty() && self.settings.presets.is_empty() {
                        self.show_favorites = false;
                    }
                    ui.close();
                }
                if ui
                    .add_enabled(
                        self.shortcut_result.is_none(),
                        egui::Button::new(icons::label(icons::DESKTOP, tr("shortcut.create"))),
                    )
                    .clicked()
                {
                    let (tx, rx) = std::sync::mpsc::channel();
                    self.shortcut_result = Some(rx);
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        let _ = tx.send(crate::shortcut::create(tool));
                        ctx.request_repaint();
                    });
                    ui.close();
                }
            })
        });
        more.clicked() || popup.is_some()
    }

    /// Opens a category, leaving the editor and favorites view and clearing the search.
    fn open_category(&mut self, category: Category) {
        self.show_favorites = false;
        self.category = category;
        self.in_editor = false;
        self.search.clear();
    }

    /// Why a tool can't run here, if it can't.
    fn unavailable_reason(&self, tool: Tool) -> Option<String> {
        if let Some(missing) = self.toolbox.missing(tool.requires()) {
            return Some(trf("availability.missing", &[("program", &missing.name())]));
        }
        let encoder = tool.required_encoder()?;
        (!self.toolbox.has_encoder(encoder))
            .then(|| trf("availability.no_encoder", &[("encoder", &encoder)]))
    }

    fn accepts(&self, path: &Path) -> bool {
        accepts_input(self.tool.input_kind(), path)
    }

    fn add_files(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        let mut known: HashSet<PathBuf> = self.files.iter().cloned().collect();
        let mut skipped = 0usize;
        let mut added = Vec::new();
        for path in paths {
            if !self.accepts(&path) {
                skipped += 1;
            } else if known.insert(path.clone()) {
                added.push(path.clone());
                self.files.push(path);
            }
        }
        self.probe_details(added);
        if skipped > 0 {
            self.toasts.push(
                ToastKind::Error,
                trf("notice.skipped", &[("count", &skipped)]),
            );
        }
    }

    /// Records the size of new files and finds media lengths in the background.
    fn probe_details(&mut self, added: Vec<PathBuf>) {
        self.probe_generation = self.probe_generation.wrapping_add(1);
        let generation = self.probe_generation;
        for path in &added {
            let bytes = std::fs::metadata(path)
                .ok()
                .filter(|m| m.is_file())
                .map(|m| m.len());
            self.details.insert(
                path.clone(),
                FileDetails {
                    bytes,
                    duration: None,
                    info: None,
                    probed: false,
                    generation,
                },
            );
        }
        let Some(ffmpeg) = self.toolbox.get(External::Ffmpeg) else {
            for path in &added {
                if let Some(detail) = self.details.get_mut(path) {
                    detail.probed = true;
                }
            }
            return;
        };
        for path in added.iter().skip(MAX_PROBED_FILES) {
            if let Some(detail) = self.details.get_mut(path) {
                detail.probed = true;
            }
        }
        if !matches!(self.tool.input_kind(), InputKind::Media | InputKind::Slides)
            || added.is_empty()
        {
            return;
        }
        let ffmpeg = ffmpeg.to_path_buf();
        let (tx, notify) = (self.probe_tx.clone(), Arc::clone(&self.notifier));
        std::thread::spawn(move || {
            for path in added.into_iter().take(MAX_PROBED_FILES) {
                let info = ffmpeg::probe(&ffmpeg, &path, None).ok();
                if tx.send((generation, path, info)).is_err() {
                    return;
                }
                notify();
            }
        });
    }

    fn poll_details(&mut self) {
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

    fn invalidate_input_picker(&mut self) {
        self.input_generation = self.input_generation.wrapping_add(1);
    }

    /// The dialogs that add files, as long as the same tool is open.
    fn input_dialog(&self) -> Id {
        Id::unique(("add_files", self.input_generation))
    }

    fn pick_files(&self, ctx: &egui::Context) {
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
    fn folder_dialog(&self) -> Id {
        Id::unique(("add_folder", self.input_generation))
    }

    /// Adds every matching file under a folder, recursively.
    fn add_folder(&self, ctx: &egui::Context) {
        let kind = self.tool.input_kind();
        let pick = move || {
            let root = rfd::FileDialog::new().pick_folder()?;
            // One more than is added tells whether the folder has more.
            Some(scan_input_folder(root, kind, MAX_SCAN_FILES + 1))
        };
        picker::open(ctx, self.folder_dialog(), pick);
    }

    fn pick_iso_files(&self, ctx: &egui::Context) {
        let pick = || {
            rfd::FileDialog::new()
                .add_filter("ISO", &["iso"])
                .pick_files()
        };
        picker::open(ctx, self.input_dialog(), pick);
    }

    fn enqueue(&mut self, ctx: &egui::Context) {
        if self.tool == Tool::MediaInfo {
            return;
        }
        // The last look can be old: the window sleeps when nothing happens.
        self.look_for_files();
        if let Some(reason) = self.input_missing() {
            self.toasts.push(ToastKind::Error, reason);
            return;
        }
        let mut claimed: HashSet<PathBuf> = self.queue.claimed_outputs().cloned().collect();
        let device = [PathBuf::from(self.settings.cd_device.trim())];
        let files: &[PathBuf] = if self.tool.input_kind() == InputKind::Device {
            &device
        } else {
            &self.files
        };
        let selection = Selection {
            tool: self.tool,
            files,
            url: &self.url,
            output_dir: self.settings.output_dir.as_deref(),
            options: &self.settings.options,
        };
        let planned = if self.tool == Tool::EditTags {
            self.tag_editor.sync(&self.files, &self.details);
            self.tag_editor.plan(&selection, &mut claimed)
        } else {
            plan_jobs(&selection, &mut claimed)
        };
        match planned {
            Ok(specs) => {
                // Downloads are listed under the video's title once it is known.
                let title = match self.link.as_ref().map(|l| (&l.url, &l.state)) {
                    Some((url, LinkState::Ready(info)))
                        if self.tool == Tool::Download && *url == self.url.trim() =>
                    {
                        Some(info.title.clone()).filter(|t| !t.is_empty())
                    }
                    _ => None,
                };
                specs
                    .into_iter()
                    .for_each(|s| self.queue.push_titled(s, title.clone()));
                // A dialog still open for these files must not change the next ones.
                picker::forget(ctx, [SUBTITLE, WATERMARK].map(Id::unique));
                self.files.clear();
                self.invalidate_input_picker();
                self.tag_editor = tag_editor::TagEditor::default();
                self.url.clear();
                self.settings.options.edit = Edit::default();
                // Back to the tools, where the queue shows the new jobs.
                self.in_editor = false;
                // "Start recording" and "Download" mean now; everything else waits for Start.
                if self.settings.start_on_add
                    || matches!(
                        self.tool,
                        Tool::Record | Tool::RecordAudio | Tool::Screenshot | Tool::Download
                    )
                {
                    self.queue.is_running = true;
                }
            }
            Err(e) => self.toasts.push(ToastKind::Error, e.to_string()),
        }
    }

    fn can_enqueue(&self) -> bool {
        self.tool != Tool::MediaInfo && self.blocker().is_none()
    }

    /// What is still missing before the tool can run, in plain words.
    fn blocker(&self) -> Option<String> {
        self.unavailable_reason(self.tool)
            .or_else(|| self.input_missing())
            .or_else(|| self.options_error())
    }

    fn options_error(&self) -> Option<String> {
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
    fn input_missing(&self) -> Option<String> {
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
                if let Some(missing) = &self.missing_file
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

    /// Looks whether the added files are still there: when the list changes,
    /// and once a second, not in every frame. Files can be on a slow disk.
    fn check_files(&mut self, ctx: &egui::Context) {
        let count = self.files.len();
        let fresh = self
            .files_checked
            .is_some_and(|(at, n)| n == count && at.elapsed() < FILE_CHECK_EVERY);
        if fresh {
            return;
        }
        self.look_for_files();
        if self.missing_file.is_some() {
            // Notice when the file comes back, too.
            ctx.request_repaint_after(FILE_CHECK_EVERY);
        }
    }

    fn look_for_files(&mut self) {
        self.missing_file = self.files.iter().find(|p| !p.exists()).cloned();
        self.files_checked = Some((Instant::now(), self.files.len()));
    }

    /// How many jobs the main action will add.
    fn job_count(&self) -> usize {
        match (self.tool.input_kind(), self.tool.arity()) {
            (InputKind::Url | InputKind::Device | InputKind::Capture, _) => 1,
            (_, InputArity::EachFile) => self.files.len(),
            _ => 1,
        }
    }

    /// One sentence telling the user what pressing the main button will do.
    fn ready_summary(&self) -> String {
        let place = match (self.settings.output_dir.as_deref(), self.tool) {
            (Some(dir), _) => trf("ready.in_folder", &[("folder", &file_name(dir))]),
            // Downloads have no source file; they go to the Downloads folder.
            (None, Tool::Download) => tr("ready.in_downloads").to_owned(),
            // Recordings and screenshots have no source either.
            (None, tool) => match jobs::default_output_dir(tool) {
                Some(dir) => trf("ready.in_folder", &[("folder", &file_name(&dir))]),
                None => tr("ready.beside_source").to_owned(),
            },
        };
        match self.job_count() {
            1 => trf("ready.summary_one", &[("where", &place)]),
            count => trf("ready.summary", &[("count", &count), ("where", &place)]),
        }
    }

    fn handle_input(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            self.add_files(dropped);
            if !self.files.is_empty() {
                self.in_editor = true;
            }
        }
        if ctx.input_mut(|i| i.consume_shortcut(&ADD_FILES)) {
            self.pick_files(ctx);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&ENQUEUE)) && self.can_enqueue() {
            self.enqueue(ctx);
        }
        if !self.show_settings
            && self.preview.is_none()
            && self.media_info.is_none()
            && !egui::Popup::is_any_open(ctx)
            && ctx.input_mut(|input| input.consume_shortcut(&FIND_TOOLS))
        {
            self.in_editor = false;
            ctx.memory_mut(|memory| memory.request_focus(Id::unique("tool_search")));
        }
        // Escape leaves a tool, unless it is closing something else first.
        if self.in_editor
            && !self.show_settings
            && self.preview.is_none()
            && self.media_info.is_none()
            && !egui::Popup::is_any_open(ctx)
            && ctx.memory(|m| m.focused().is_none())
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            self.in_editor = false;
        }
        // In the downloader, Ctrl+V works even when the address box isn't selected.
        if self.in_editor
            && self.tool.input_kind() == InputKind::Url
            && ctx.memory(|m| m.focused().is_none())
            && let Some(text) = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Paste(text) => Some(text.clone()),
                    _ => None,
                })
            })
        {
            self.url = text.trim().to_owned();
        }
    }

    fn apply_theme(&self, ctx: &egui::Context) {
        theme::apply(ctx, self.settings.theme, self.settings.reduce_motion);
    }

    /// Tells the window frame (the title bar and its buttons, where the
    /// system draws them) which theme the app is showing, so they match.
    fn sync_window_theme(&mut self, ctx: &egui::Context) {
        // "System" follows the desktop as it changes (see theme.rs).
        let preference = self.settings.theme.preference();
        if ctx.options(|o| o.theme_preference) != preference {
            ctx.set_theme(preference);
        }
        let theme = ctx.theme();
        if self.window_theme != Some(theme) {
            self.window_theme = Some(theme);
            ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(match theme {
                egui::Theme::Dark => egui::SystemTheme::Dark,
                egui::Theme::Light => egui::SystemTheme::Light,
            }));
        }
    }

    // ── Task lists ──────────────────────────────────────────────────────

    /// Handles the files chosen in the dialogs that no single control owns.
    fn take_picked_files(&mut self, ctx: &egui::Context) {
        if let Some(paths) = picker::take(ctx, self.input_dialog()) {
            self.add_files(paths);
        }
        if let Some(mut paths) = picker::take(ctx, self.folder_dialog()) {
            if paths.len() > MAX_SCAN_FILES {
                paths.truncate(MAX_SCAN_FILES);
                let count = [("count", &paths.len() as &dyn std::fmt::Display)];
                self.toasts
                    .push(ToastKind::Error, trf("notice.scan_limit", &count));
            }
            self.add_files(paths);
        }
        if let Some(path) = take_one(ctx, SAVE_LIST) {
            self.save_task_list(&path);
        }
        if let Some(path) = take_one(ctx, LOAD_LIST) {
            self.load_task_list(&path);
        }
    }

    fn save_task_list(&mut self, path: &Path) {
        let specs: Vec<&JobSpec> = self
            .queue
            .jobs()
            .iter()
            .filter(|j| !matches!(j.state, JobState::Done { .. }))
            .map(|j| &j.spec)
            .collect();
        let result = serde_json::to_vec_pretty(&specs)
            .map_err(std::io::Error::other)
            .and_then(|bytes| std::fs::write(path, bytes));
        match result {
            Ok(()) => self.toasts.push(
                ToastKind::Success,
                trf("notice.list_saved", &[("count", &specs.len())]),
            ),
            Err(e) => self
                .toasts
                .push(ToastKind::Error, trf("error.io", &[("error", &e)])),
        }
    }

    fn load_task_list(&mut self, path: &Path) {
        let read = std::fs::metadata(path).and_then(|m| {
            if m.len() > MAX_TASK_LIST_BYTES {
                Err(std::io::Error::other(tr("error.list_too_big")))
            } else {
                std::fs::read(path)
            }
        });
        let parsed = read
            .map_err(|e| trf("error.io", &[("error", &e)]))
            .and_then(|bytes| {
                serde_json::from_slice::<Vec<JobSpec>>(&bytes)
                    .map_err(|_| tr("error.bad_list").to_owned())
            });
        match parsed {
            Ok(specs) => {
                for spec in &specs {
                    if let Err(e) = spec.validate() {
                        self.toasts.push(ToastKind::Error, e.to_string());
                        return;
                    }
                }
                let mut claimed: HashSet<PathBuf> = self.queue.claimed_outputs().cloned().collect();
                let mut allocator = OutputAllocator::new(&mut claimed);
                for mut spec in specs {
                    spec.output = fresh_output(&spec, &mut allocator);
                    self.queue.push(spec);
                }
            }
            Err(message) => self.toasts.push(ToastKind::Error, message),
        }
    }

    // ── After-done actions ──────────────────────────────────────────────

    fn check_after_done(&mut self, ctx: &egui::Context) {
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
    fn shutdown_window(&mut self, ctx: &egui::Context) {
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

    // ── Closing ─────────────────────────────────────────────────────────

    /// Closing the window stops the jobs, so ask first while there are any.
    fn catch_close(&mut self, ctx: &egui::Context) {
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

    fn leaving_window(&mut self, ctx: &egui::Context) {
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

    fn leave(&mut self, leaving: Leaving, ctx: &egui::Context) {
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

    // ── Toolbar ─────────────────────────────────────────────────────────

    /// Just the app's name and Settings: queue controls live on the queue,
    /// and the output folder sits beside the button that adds jobs.
    /// Start or Pause, then the buttons for what is in the queue right now:
    /// a button only shows when it has something to act on.
    fn queue_controls(&mut self, ui: &mut egui::Ui) {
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
            self.queue.retry_failed();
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
    fn queue_menu(&mut self, ui: &mut egui::Ui) {
        // When it doesn't fit at the end, it goes on the next line.
        let pinned = ui.layout().main_dir() == dir::trailing(Align::Center).main_dir();
        if !pinned {
            ui.end_row();
        }
        let has_jobs = !self.queue.jobs().is_empty();
        self.more_menu(ui, has_jobs);
    }

    /// The ⋮ button with Save list (when there is one) and Load list.
    fn more_menu(&mut self, ui: &mut egui::Ui, can_save: bool) {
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

    /// The Settings button in the sidebar's header, like the menu button in
    /// GNOME Settings, with a dot when an update is waiting there.
    fn settings_button(&mut self, ui: &mut egui::Ui) {
        let news = self.update_news();
        let settings = widgets::icon_button(
            ui,
            icons::GEAR,
            tr("action.settings"),
            Kind::Ghost,
            Size::Regular,
        );
        if news {
            // A dot on the button's top end corner: an update is waiting in Settings.
            let r = settings.rect;
            let x = dir::mirror_x(r, r.max.x - 9.0, 0.0);
            let p = theme::palette(ui);
            ui.painter()
                .circle_filled(egui::pos2(x, r.min.y + 7.0), 4.0, p.accent);
        }
        if settings
            .on_hover_text_at_pointer(if news {
                tr("update.available_hint")
            } else {
                tr("action.settings")
            })
            .clicked()
        {
            self.show_settings = !self.show_settings;
            if news {
                self.settings_tab = SettingsTab::Updates;
            }
        }
    }

    /// "Change…" (and "Reset" once changed) beside the sentence that says
    /// where the files will be saved.
    /// How wide [`Self::output_dir_picker`] draws its buttons.
    fn output_dir_picker_width(&self, ui: &egui::Ui) -> f32 {
        let change =
            widgets::button_width(ui, Some(icons::FOLDER), tr("action.change"), Size::Small);
        match self.settings.output_dir {
            Some(_) => {
                change
                    + ui.spacing().item_spacing.x
                    + widgets::button_width(ui, Some(icons::X), tr("action.reset"), Size::Small)
            }
            None => change,
        }
    }

    fn output_dir_picker(&mut self, ui: &mut egui::Ui) {
        let change = widgets::button(
            ui,
            Some(icons::FOLDER),
            tr("action.change"),
            Kind::Ghost,
            Size::Small,
        )
        .on_hover_text(tr("hint.output_change"))
        .clicked();
        if let Some(dir) = picker::choose(ui.ctx(), Id::unique("output_folder"), change, || {
            rfd::FileDialog::new().pick_folder()
        }) {
            self.settings.output_dir = Some(dir);
        }
        if self.settings.output_dir.is_some()
            && widgets::button(
                ui,
                Some(icons::X),
                tr("action.reset"),
                Kind::Ghost,
                Size::Small,
            )
            .on_hover_text(tr("hint.output_reset"))
            .clicked()
        {
            self.settings.output_dir = None;
        }
    }

    // ── Sidebar ─────────────────────────────────────────────────────────

    fn sidebar(&mut self, ui: &mut egui::Ui, rail: bool) {
        if rail {
            ui.vertical_centered(|ui| {
                widgets::icon_tile(ui, art::LOGO, 26.0, true);
                ui.add_space(6.0);
                self.settings_button(ui);
            });
            ui.add_space(10.0);
            self.sidebar_lists(ui);
            return;
        }
        ui.horizontal(|ui| {
            ui.set_min_height(HEADER_HEIGHT);
            app_title(ui);
            ui.with_layout(dir::trailing(Align::Center), |ui| {
                self.settings_button(ui);
            });
        });
        ui.add_space(10.0);
        // Searching shows the matching tools from every category, and leaves
        // an open tool to show them.
        let (search, mut clear_search) = tool_search(ui, &mut self.search);
        let search = search.on_hover_text(ui.ctx().format_shortcut(&FIND_TOOLS));
        if search.changed() {
            self.reset_tool_scroll = true;
        }
        clear_search |= search.has_focus() && ui.input(|input| input.key_pressed(Key::Escape));
        if clear_search {
            self.search.clear();
            search.request_focus();
        }
        if search.changed() && !self.search.trim().is_empty() {
            self.in_editor = false;
        }
        ui.add_space(10.0);
        self.sidebar_lists(ui);
    }

    /// Favorites and the category list, full width or as icons in the rail.
    fn sidebar_lists(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical()
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                if !self.settings.favorite_tools.is_empty() || !self.settings.presets.is_empty() {
                    card_frame(ui).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let selected = self.show_favorites && self.search.trim().is_empty();
                        if widgets::nav_item(
                            ui,
                            Some(art::Art {
                                glyph: icons::STAR,
                                hue: art::hue::AMBER,
                            }),
                            tr("favorites.title"),
                            selected,
                            false,
                            Some(self.settings.favorite_tools.len() + self.settings.presets.len()),
                        )
                        .clicked()
                        {
                            self.show_favorites = true;
                            self.in_editor = false;
                            self.search.clear();
                        }
                    });
                    ui.add_space(10.0);
                }
                widgets::nav_list(ui, "categories", |ui| {
                    let mut chosen = None;
                    for (i, category) in Category::ALL.into_iter().enumerate() {
                        let selected = !self.show_favorites
                            && self.category == category
                            && self.search.is_empty();
                        let item = widgets::nav_item(
                            ui,
                            Some(art::category(category)),
                            category.label(),
                            selected,
                            false,
                            None,
                        );
                        if selected {
                            chosen = Some((i, item.rect));
                        }
                        if item.clicked() {
                            self.open_category(category);
                        }
                    }
                    chosen
                });
            });
    }

    // ── Tool grid ───────────────────────────────────────────────────────

    /// Page title stays above the independently scrolling tool cards.
    fn tool_grid_header(&self, ui: &mut egui::Ui) {
        let searching = !self.search.trim().is_empty();
        ui.horizontal(|ui| {
            if searching {
                ui.label(RichText::new(tr("grid.results")).heading().strong());
            } else if self.show_favorites {
                widgets::icon_tile(
                    ui,
                    art::Art {
                        glyph: icons::STAR,
                        hue: art::hue::AMBER,
                    },
                    32.0,
                    true,
                );
                ui.label(RichText::new(tr("favorites.title")).heading().strong());
            } else {
                widgets::icon_tile(ui, art::category(self.category), 32.0, true);
                ui.add_space(4.0);
                ui.label(RichText::new(self.category.label()).heading().strong());
            }
        });
        if !searching && !self.show_favorites {
            ui.add_space(2.0);
            ui.add(
                Label::new(
                    RichText::new(self.category.description()).color(theme::palette(ui).text_weak),
                )
                .wrap(),
            );
        }
        ui.add_space(10.0);
    }

    fn tool_grid(&mut self, ui: &mut egui::Ui) {
        let searching = !self.search.trim().is_empty();
        let terms: Vec<_> = self
            .search
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let tools: Vec<_> = if searching {
            Category::ALL
                .into_iter()
                .flat_map(Category::tools)
                .filter(|tool| tool_matches_search(*tool, &terms))
                .collect()
        } else if self.show_favorites {
            self.settings.favorite_tools.clone()
        } else {
            self.category.tools()
        };
        let favorites = self.show_favorites && !searching;
        if tools.is_empty() && !(favorites && !self.settings.presets.is_empty()) {
            widgets::empty_state(
                ui,
                if self.show_favorites && !searching {
                    icons::STAR
                } else {
                    icons::MAGNIFYING_GLASS
                },
                tr(if self.show_favorites && !searching {
                    "favorites.empty"
                } else {
                    "grid.no_results"
                }),
                160.0,
            );
            return;
        }
        if self.toolbox.get(External::Ffmpeg).is_none()
            && tools
                .iter()
                .any(|tool| tool.requires().contains(&External::Ffmpeg))
        {
            widgets::chip(
                ui,
                icons::WARNING,
                &trf(
                    "availability.missing",
                    &[("program", &External::Ffmpeg.name())],
                ),
                theme::palette(ui).warning,
            );
            ui.add_space(12.0);
        }
        if searching {
            // Category headings make results from the whole app easy to distinguish.
            for category in Category::ALL {
                let matches: Vec<_> = tools
                    .iter()
                    .copied()
                    .filter(|tool| tool.category() == category)
                    .collect();
                if matches.is_empty() {
                    continue;
                }
                ui.push_id(("search_category", category), |ui| {
                    group_title(ui, category.label());
                    ui.add_space(8.0);
                    self.tool_cards(ui, &matches, false);
                });
                ui.add_space(20.0);
            }
        } else if self.show_favorites {
            if !self.settings.presets.is_empty() {
                group_title(ui, tr("preset.title"));
                ui.add_space(8.0);
                self.preset_cards(ui);
                if !tools.is_empty() {
                    ui.add_space(20.0);
                    group_title(ui, tr("favorites.tools"));
                    ui.add_space(8.0);
                }
            }
            self.tool_cards(ui, &tools, true);
        } else {
            for group in self.category.groups() {
                ui.push_id((self.category, group.key), |ui| {
                    if group.secondary {
                        widgets::collapsible_section(
                            ui,
                            "more_formats",
                            None,
                            group.label(),
                            None,
                            |ui| {
                                ui.add_space(8.0);
                                self.tool_cards(ui, &group.tools, false);
                            },
                        );
                    } else {
                        group_title(ui, group.label());
                        ui.add_space(8.0);
                        self.tool_cards(ui, &group.tools, false);
                    }
                });
                ui.add_space(20.0);
            }
        }
    }

    /// Saved presets as cards: a click runs one on the files already added, or
    /// opens its tool with its settings.
    fn preset_cards(&mut self, ui: &mut egui::Ui) {
        let card_width = widgets::card_width(ui);
        let mut picked = None;
        let presets = self.settings.presets.clone();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = widgets::CARD_GAP;
            for preset in &presets {
                widgets::tool_card_cell(ui, card_width, |ui| {
                    ui.push_id(("preset", preset.id), |ui| {
                        let reason = self.unavailable_reason(preset.tool);
                        let mut hover = preset_summary(preset);
                        if let Some(r) = &reason {
                            hover = format!("{hover}\n\n{} {r}", icons::WARNING);
                        }
                        let card = widgets::tool_card(
                            ui,
                            card_width,
                            art::Art {
                                glyph: icons::LIGHTNING,
                                ..art::tool(preset.tool)
                            },
                            &preset.name,
                            &preset_summary(preset),
                            reason.is_some(),
                        )
                        .on_hover_text(hover);
                        let mut actions = card_actions(ui, card.rect, "preset_actions");
                        let menu_clicked = self.preset_menu(&mut actions, preset, Some(card.rect));
                        if card.clicked() && !menu_clicked {
                            picked = Some(preset.id);
                        }
                    })
                });
            }
        });
        if let Some(id) = picked {
            self.use_preset(id);
        }
    }

    /// Rename and delete for a preset card.
    fn preset_menu(
        &mut self,
        ui: &mut egui::Ui,
        preset: &settings::Preset,
        card: Option<egui::Rect>,
    ) -> bool {
        let more = widgets::actions_button(ui, tr("preset.actions"), card);
        #[cfg(debug_assertions)]
        if crate::devshot::wants_menu("preset_actions")
            && self
                .settings
                .presets
                .first()
                .is_some_and(|p| p.id == preset.id)
        {
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&more));
        }
        let popup = card_menu(&more).show(|ui| {
            dir::menu(ui, |ui| {
                if ui
                    .button(icons::label(icons::SLIDERS, tr("preset.open")))
                    .on_hover_text(tr("preset.open_hint"))
                    .clicked()
                {
                    self.open_preset(preset.id);
                    ui.close();
                }
                if ui
                    .button(icons::label(icons::PENCIL_SIMPLE, tr("preset.rename")))
                    .clicked()
                {
                    self.preset_dialog = Some(PresetDialog {
                        id: Some(preset.id),
                        name: preset.name.clone(),
                    });
                    ui.close();
                }
                ui.separator();
                if ui
                    .button(
                        RichText::new(icons::label(icons::TRASH, tr("preset.delete")))
                            .color(theme::palette(ui).danger),
                    )
                    .clicked()
                {
                    if let Some((index, removed)) = self.settings.remove_preset(preset.id) {
                        let undo = self.toasts.push_action(
                            ToastKind::Success,
                            trf("preset.deleted", &[("name", &preset.name)]),
                            tr("action.undo"),
                        );
                        // Only the last few toasts stay up to be undone.
                        if self.deleted_presets.len() == 4 {
                            self.deleted_presets.remove(0);
                        }
                        self.deleted_presets.push((undo, index, removed));
                    }
                    self.presets_changed();
                    ui.close();
                }
            })
        });
        more.clicked() || popup.is_some()
    }

    /// The editor's presets button: run or open a saved preset, or save the
    /// open tool and its settings as a new one.
    fn presets_button(&mut self, ui: &mut egui::Ui) {
        let button = widgets::compact_icon_button(ui, icons::LIGHTNING, tr("preset.title"));
        #[cfg(debug_assertions)]
        if crate::devshot::wants_menu("presets") {
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&button));
        }
        egui::Popup::menu(&button).show(|ui| {
            dir::menu(ui, |ui| {
                ui.set_max_width(PRESET_MENU_WIDTH);
                // Saving is what this menu is always for, so it comes first.
                if ui
                    .add_enabled(
                        self.tool != Tool::MediaInfo,
                        egui::Button::new(icons::label(icons::PLUS, tr("preset.save"))),
                    )
                    .clicked()
                {
                    self.preset_dialog = Some(PresetDialog {
                        id: None,
                        name: self.tool_title(),
                    });
                    ui.close();
                }
                ui.separator();
                let weak = theme::palette(ui).text_weak;
                if self.settings.presets.is_empty() {
                    ui.add(
                        Label::new(RichText::new(tr("preset.empty")).color(weak).small()).wrap(),
                    );
                    return;
                }
                // This tool's presets first: they keep the files already added.
                let mut presets: Vec<_> = self.settings.presets.iter().collect();
                presets.sort_by_key(|p| p.tool != self.tool);
                let mut picked = None;
                for preset in presets {
                    // The name sits at the start and gives way to "…"; the
                    // tool sits at the end.
                    use egui::AtomExt as _;
                    let name = RichText::new(&preset.name).atom_shrink(true);
                    let tool = RichText::new(preset.tool.label()).color(weak).small();
                    let button = if dir::is_rtl() {
                        egui::Button::new((name, icons::LIGHTNING)).left_text(tool)
                    } else {
                        egui::Button::new((icons::LIGHTNING, name)).right_text(tool)
                    };
                    let row = ui.add(button.truncate()).on_hover_text(format!(
                        "{}\n{}",
                        preset.name,
                        preset_summary(preset)
                    ));
                    if row.clicked() {
                        picked = Some(preset.id);
                        ui.close();
                    }
                }
                if let Some(id) = picked {
                    self.use_preset(id);
                }
            })
        });
    }

    /// The name box for saving or renaming a preset.
    fn preset_window(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.preset_dialog else {
            return;
        };
        let width = (ctx.content_rect().width() - 64.0).clamp(1.0, 400.0);
        let mut save = false;
        let modal = dialog_box(ctx, "preset_dialog").show(ctx, |ui| {
            ui.set_width(width);
            dir::vertical(ui, |ui| {
                ui.heading(tr(if dialog.id.is_some() {
                    "preset.rename_title"
                } else {
                    "preset.save_title"
                }));
                if dialog.id.is_none() {
                    ui.add_space(4.0);
                    ui.add(
                        Label::new(
                            RichText::new(tr("preset.save_hint"))
                                .color(theme::palette(ui).text_weak),
                        )
                        .wrap(),
                    );
                }
                ui.add_space(10.0);
                let edit = ui.add(
                    TextEdit::singleline(&mut dialog.name)
                        .hint_text(tr("preset.name"))
                        .align(egui::Align2([dir::start(), Align::Center]))
                        .char_limit(settings::MAX_PRESET_NAME)
                        .margin(Margin::symmetric(10, 8))
                        .desired_width(f32::INFINITY),
                );
                if ui.memory(|m| m.focused().is_none()) {
                    edit.request_focus();
                }
                let valid = !settings::clean_preset_name(&dialog.name).is_empty();
                save |= valid && edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.add_space(14.0);
                ui.with_layout(dir::trailing(Align::Center), |ui| {
                    save |= ui
                        .add_enabled_ui(valid, |ui| {
                            widgets::button(
                                ui,
                                None,
                                tr("action.save"),
                                Kind::Primary,
                                Size::Regular,
                            )
                        })
                        .inner
                        .clicked();
                    if widgets::button(
                        ui,
                        None,
                        tr("action.cancel"),
                        Kind::Secondary,
                        Size::Regular,
                    )
                    .clicked()
                    {
                        ui.close();
                    }
                });
            });
        });
        if save {
            let dialog = self.preset_dialog.take().expect("open");
            match dialog.id {
                Some(id) => self.settings.rename_preset(id, &dialog.name),
                None => {
                    self.settings.add_preset(
                        &dialog.name,
                        self.tool,
                        &self.settings.options.clone(),
                    );
                    self.toasts.push(
                        ToastKind::Success,
                        trf(
                            "preset.saved",
                            &[("name", &settings::clean_preset_name(&dialog.name))],
                        ),
                    );
                }
            }
            self.presets_changed();
        } else if modal.should_close() {
            self.preset_dialog = None;
        }
    }

    fn tool_cards(&mut self, ui: &mut egui::Ui, tools: &[Tool], show_category: bool) {
        let card_width = widgets::card_width(ui);
        let mut picked = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = widgets::CARD_GAP;
            for &tool in tools {
                widgets::tool_card_cell(ui, card_width, |ui| {
                    ui.push_id(tool, |ui| {
                        let reason = self.unavailable_reason(tool);
                        let subtitle = if show_category {
                            tool.category().label().to_owned()
                        } else {
                            card_detail(tool)
                        };
                        let hover = match &reason {
                            Some(r) => format!("{}\n\n{} {r}", tool.description(), icons::WARNING),
                            None => tool.description().to_owned(),
                        };
                        let card = widgets::tool_card(
                            ui,
                            card_width,
                            art::tool(tool),
                            tool.label(),
                            &subtitle,
                            reason.is_some(),
                        )
                        .on_hover_text(hover);
                        let mut actions = card_actions(ui, card.rect, "tool_actions");
                        let menu_clicked = self.tool_menu(&mut actions, tool, Some(card.rect));
                        if card.clicked() && !menu_clicked {
                            picked = Some(tool);
                        }
                    })
                });
            }
        });
        if let Some(tool) = picked {
            self.select_tool(tool);
        }
    }

    fn browse_label(&self) -> &'static str {
        if !self.search.trim().is_empty() {
            tr("grid.results")
        } else if self.show_favorites {
            tr("favorites.title")
        } else {
            self.category.label()
        }
    }

    // ── Task editor ─────────────────────────────────────────────────────

    /// The collage canvas beside its inspector, filling `size`.
    fn collage_workspace(&mut self, ui: &mut egui::Ui, size: egui::Vec2) {
        let (workspace, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let wide = size.x >= 680.0;
        let inspector_width = if wide {
            320.0
        } else {
            (size.x * 0.42).clamp(160.0, 240.0)
        };
        let inspector = egui::Rect::from_min_max(
            egui::pos2(workspace.max.x - inspector_width, workspace.min.y),
            workspace.max,
        );
        let canvas = egui::Rect::from_min_max(
            workspace.min,
            egui::pos2(inspector.min.x - 12.0, workspace.max.y),
        );
        let p = theme::palette(ui);
        ui.painter().rect_filled(inspector, 10, p.sunken);
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(inspector.shrink(14.0))
                .layout(dir::column()),
            |ui| {
                ui.set_width(inspector_width - 28.0);
                theme::page_scroll()
                    .id_salt(("collage_inspector", self.collage_editor.tab()))
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        self.collage_editor.inspector(
                            ui,
                            &mut self.files,
                            &mut self.settings.options,
                        );
                        if self.collage_editor.output_tab() {
                            let opts = &mut self.settings.options;
                            ui.separator();
                            ui.label(tr("option.quality"));
                            ui.horizontal_wrapped(|ui| {
                                for quality in Quality::ALL {
                                    ui.selectable_value(
                                        &mut opts.quality,
                                        quality,
                                        quality.label(),
                                    );
                                }
                            });
                            dir::checkbox(ui, &mut opts.grayscale, tr("option.grayscale"));
                            ui.separator();
                            ui.label(tr("option.watermark"));
                            if let Some(path) = &opts.edit.watermark {
                                ui.label(
                                    RichText::new(
                                        path.file_name().unwrap_or_default().to_string_lossy(),
                                    )
                                    .small(),
                                );
                            }
                            ui.horizontal_wrapped(|ui| {
                                let choose = ui.button(tr("action.choose")).clicked();
                                let exts = &["png", "jpg", "jpeg", "webp"];
                                if let Some(path) = choose_file(ui, WATERMARK, choose, exts) {
                                    opts.edit.watermark = Some(path);
                                }
                                if opts.edit.watermark.is_some()
                                    && widgets::icon_button(
                                        ui,
                                        icons::X,
                                        tr("action.clear"),
                                        Kind::Ghost,
                                        Size::Small,
                                    )
                                    .clicked()
                                {
                                    opts.edit.watermark = None;
                                }
                            });
                            if opts.edit.watermark.is_some() {
                                let mut corner =
                                    opts.edit.watermark_corner.unwrap_or(Corner::BottomRight);
                                combo(
                                    ui,
                                    "collage_watermark_corner",
                                    &mut corner,
                                    &Corner::ALL,
                                    |corner| corner.label().to_owned(),
                                );
                                opts.edit.watermark_corner = Some(corner);
                            }
                        }
                    });
            },
        );
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(canvas)
                .layout(dir::column()),
            |ui| {
                self.collage_editor.show(
                    ui,
                    &mut self.files,
                    &mut self.settings.options,
                    self.toolbox.get(External::Ffmpeg).map(Path::to_path_buf),
                );
            },
        );
    }

    /// The tool window: files on the left, settings (or the video) on the right,
    /// sized to the window so nothing scrolls except long lists.
    fn task_editor(&mut self, ui: &mut egui::Ui) {
        self.editor_header(ui);
        ui.add_space(12.0);
        if self.tool == Tool::MediaInfo {
            self.media_info_page(ui);
            return;
        }
        if self.tool == Tool::JoinImages {
            self.add_buttons(ui);
            ui.add_space(8.0);
            self.collage_editor.prepare(&mut self.settings.options);
            // The canvas and inspector need room to work; a short window
            // scrolls the page instead of squeezing them until they spill over.
            let size = ui.available_size();
            if size.y >= COLLAGE_MIN_HEIGHT {
                self.collage_workspace(ui, size);
            } else {
                theme::page_scroll().id_salt("collage_page").show(ui, |ui| {
                    let size = egui::vec2(ui.available_width(), COLLAGE_MIN_HEIGHT);
                    self.collage_workspace(ui, size);
                });
            }
            return;
        }
        let (title, help) = self.input_heading();
        // A capture has nothing to add, so its first step is never "done".
        let input_done =
            self.tool.input_kind() != InputKind::Capture && self.input_missing().is_none();
        // Settings wait for the input, except for captures, which have none.
        let settings_ready = input_done || self.tool.input_kind() == InputKind::Capture;
        let size = ui.available_size();
        match self.settings_heading() {
            None if size.y >= PANEL_MIN_HEIGHT => step_panel(
                ui,
                size,
                1,
                StepState::first(input_done),
                title,
                &help,
                |ui| {
                    self.input_ui(ui, true);
                },
            ),
            None => {
                theme::page_scroll()
                    .id_salt("editor_stacked")
                    .show(ui, |ui| {
                        step(ui, 1, StepState::first(input_done), title, &help, |ui| {
                            self.input_ui(ui, false)
                        });
                    });
            }
            Some((settings_title, settings_help))
                if size.x >= TWO_COLUMN_MIN_WIDTH
                    && size.y >= PANEL_MIN_HEIGHT
                    && self.tool.input_kind() != InputKind::Capture =>
            {
                let preview = self.preview_mode();
                let share = if preview.is_some() {
                    FILES_SHARE_BESIDE_PREVIEW
                } else {
                    FILES_SHARE
                };
                let left = ((size.x - PANEL_GAP) * share).floor().max(FILES_MIN_WIDTH);
                let right = size.x - PANEL_GAP - left;
                ui.horizontal_top(|ui| {
                    let files = egui::vec2(left, size.y);
                    step_panel(
                        ui,
                        files,
                        1,
                        StepState::first(input_done),
                        title,
                        &help,
                        |ui| {
                            self.input_ui(ui, true);
                        },
                    );
                    ui.add_space(PANEL_GAP - ui.spacing().item_spacing.x);
                    let settings = egui::vec2(right, size.y);
                    step_panel(
                        ui,
                        settings,
                        2,
                        StepState::later(settings_ready),
                        settings_title,
                        settings_help,
                        |ui| {
                            let reserve = match preview {
                                Some(mode) if mode.clip => PREVIEW_RESERVE_CLIP,
                                _ => PREVIEW_RESERVE_AREA,
                            };
                            let preview_height =
                                (ui.available_height() - reserve).max(MIN_PREVIEW_HEIGHT);
                            theme::page_scroll()
                                .id_salt("settings_panel")
                                .auto_shrink([false; 2])
                                .show(ui, |ui| self.settings_step(ui, preview_height));
                        },
                    );
                });
            }
            Some((settings_title, settings_help)) => {
                theme::page_scroll()
                    .id_salt("editor_stacked")
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        step(
                            ui,
                            1,
                            StepState::first(input_done),
                            title,
                            stacked_files_help(&help, input_done),
                            |ui| self.input_ui(ui, false),
                        );
                        ui.add_space(12.0);
                        step(
                            ui,
                            2,
                            StepState::later(settings_ready),
                            settings_title,
                            settings_help,
                            |ui| {
                                self.settings_step(ui, STACKED_PREVIEW_HEIGHT);
                            },
                        );
                    });
            }
        }
    }

    /// A GNOME-style page header: a back button at the start edge and the
    /// tool's name centered over the page, with its purpose below.
    fn editor_header(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        let (row, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), theme::BUTTON_HEIGHT),
            egui::Sense::hover(),
        );
        ui.painter().text(
            row.center(),
            egui::Align2::CENTER_CENTER,
            self.tool_title(),
            egui::FontId::proportional(17.0),
            p.text,
        );
        // GNOME's thin back chevron at the start edge, pointing that way.
        let back = if dir::is_rtl() {
            icons::CARET_RIGHT
        } else {
            icons::CARET_LEFT
        };
        let mut start = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(row)
                .layout(dir::leading(Align::Center)),
        );
        if widgets::icon_button(
            &mut start,
            back,
            trf("hint.back_to", &[("category", &self.browse_label())]),
            Kind::Ghost,
            Size::Regular,
        )
        .clicked()
        {
            self.in_editor = false;
        }
        let mut end = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("editor_actions")
                .max_rect(row)
                .layout(dir::trailing(Align::Center)),
        );
        self.tool_menu(&mut end, self.tool, None);
        self.presets_button(&mut end);
        let full = self.tool.description();
        let short = first_sentence(full);
        ui.vertical_centered(|ui| {
            let label = ui.add(egui::Label::new(RichText::new(short).color(p.text_weak)).wrap());
            // The rest of the text stays one hover away.
            if short.len() < full.len() {
                label.on_hover_text(full);
            }
        });
        if let Some(reason) = self.unavailable_reason(self.tool) {
            ui.add_space(4.0);
            ui.vertical_centered(|ui| widgets::chip(ui, icons::WARNING, &reason, p.warning));
        }
    }

    /// Starts looking for disc drives, or picks up what was found: the drive
    /// already chosen stays, a default one gives way to the first drive found.
    fn poll_drives(&mut self, ctx: &egui::Context) {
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
    fn drive_picker(&mut self, ui: &mut egui::Ui) {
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
    fn input_ui(&mut self, ui: &mut egui::Ui, fill: bool) {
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
    fn input_heading(&self) -> (&'static str, String) {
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

    /// The second step's title and help, or `None` when the tool has nothing to set.
    fn settings_heading(&self) -> Option<(&'static str, &'static str)> {
        match self.tool {
            Tool::Trim => Some((tr("step.trim"), tr("help.trim"))),
            Tool::Crop => Some((tr("step.crop"), tr("help.crop"))),
            Tool::Delogo => Some((tr("step.delogo"), tr("help.delogo"))),
            Tool::Rotate => Some((tr("step.rotate"), tr("help.rotate"))),
            tool if has_options(tool) => Some((tr("step.settings"), tr("help.settings"))),
            _ => None,
        }
    }

    fn settings_step(&mut self, ui: &mut egui::Ui, preview_height: f32) {
        if let Some(mode) = self.preview_mode() {
            self.inline_preview(ui, mode, preview_height);
            ui.add_space(12.0);
        }
        if self.tool == Tool::EditTags {
            self.tag_editor.sync(&self.files, &self.details);
            self.tag_editor.show(ui);
            return;
        }
        if self.tool == Tool::Trim {
            trim_settings(ui, &mut self.settings.options);
        } else {
            line_rows(ui, |ui| self.options_ui(ui));
        }
        if let Tool::ToVideo(format) = self.tool {
            ui.add_space(4.0);
            self.advanced_video(ui, format);
            self.edit_panel(ui, true);
        } else if let Tool::ToDevice(_) = self.tool {
            ui.add_space(4.0);
            self.edit_panel(ui, true);
        } else if let Tool::ToAudio(format) = self.tool {
            ui.add_space(4.0);
            self.advanced_audio(ui, !format.is_lossless());
            self.edit_panel(ui, false);
        }
    }

    /// How the inline preview works for the current tool, if it has one.
    fn preview_mode(&self) -> Option<PreviewMode> {
        match self.tool {
            Tool::ExtractFrames if self.settings.options.frame_mode == FrameMode::Times => {
                Some(PreviewMode::MARKS)
            }
            Tool::ExtractFrames => Some(PreviewMode::CLIP),
            tool => inline_preview_mode(tool),
        }
    }

    /// The video itself, for tools whose main job is picking a part of it.
    fn inline_preview(&mut self, ui: &mut egui::Ui, mode: PreviewMode, max_height: f32) {
        let p = theme::palette(ui);
        let Some(ffmpeg) = self.toolbox.get(External::Ffmpeg) else {
            return;
        };
        if self.files.is_empty() {
            egui::Frame::new()
                .fill(p.sunken)
                .corner_radius(CornerRadius::same(10))
                .show(ui, |ui| {
                    widgets::empty_state(
                        ui,
                        icons::EYE,
                        tr("preview.add_file_first"),
                        // Short, so the settings under it still fit.
                        max_height.min(150.0),
                    );
                });
            return;
        }
        self.preview_index = self.preview_index.min(self.files.len() - 1);
        if self.files.len() > 1 {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("preview.showing")).color(p.text_weak));
                let choices: Vec<usize> = (0..self.files.len()).collect();
                let files = &self.files;
                combo(ui, "preview_file", &mut self.preview_index, &choices, |i| {
                    file_name(&files[i])
                });
                ui.label(RichText::new(icons::INFO).color(p.text_weak))
                    .on_hover_text(tr("preview.same_for_all"));
            });
            ui.add_space(4.0);
        }
        let path = &self.files[self.preview_index];
        if self.preview.as_ref().is_none_or(|v| v.path() != path) {
            self.preview = Some(Preview::open(path.clone(), ffmpeg.to_path_buf(), ui.ctx()));
        }
        let Some(preview) = self.preview.as_mut() else {
            return;
        };
        let opts = &mut self.settings.options;
        if self.tool == Tool::Delogo {
            let mut area = Some(opts.delogo);
            preview.inline(
                ui,
                &mut opts.edit,
                &mut area,
                &mut opts.frame_times,
                mode,
                max_height,
                None,
            );
            if let Some(area) = area {
                opts.delogo = area;
            }
        } else if self.tool == Tool::Rotate {
            let mut crop = opts.edit.crop.take();
            preview.inline(
                ui,
                &mut opts.edit,
                &mut crop,
                &mut opts.frame_times,
                mode,
                max_height,
                Some(&mut opts.orientation),
            );
            opts.edit.crop = crop;
        } else {
            let mut turned = opts.edit.rotation.map(options::Orientation::from);
            let mut crop = opts.edit.crop.take();
            preview.inline(
                ui,
                &mut opts.edit,
                &mut crop,
                &mut opts.frame_times,
                mode,
                max_height,
                turned.as_mut(),
            );
            opts.edit.crop = crop;
        }
    }

    /// The editor's sticky footer: what will happen, or what is still missing,
    /// next to the main action.
    fn action_bar(&mut self, ui: &mut egui::Ui) {
        if self.tool == Tool::MediaInfo {
            ui.label(tr("info.read_only"));
            return;
        }
        let p = theme::palette(ui);
        let blocker = self.blocker();
        ui.horizontal(|ui| {
            ui.set_min_height(44.0);
            ui.with_layout(dir::trailing(Align::Center), |ui| {
                let (icon, label) = self.primary_action();
                if ui
                    .add_enabled_ui(blocker.is_none(), |ui| {
                        widgets::button(ui, Some(icon), label, Kind::Primary, Size::Large)
                    })
                    .inner
                    .on_hover_text(ui.ctx().format_shortcut(&ENQUEUE))
                    .clicked()
                {
                    self.enqueue(ui.ctx());
                }
                ui.add_space(10.0);
                ui.with_layout(dir::leading(Align::Center), |ui| {
                    let (glyph, color, text, text_color) = match &blocker {
                        Some(reason) => (icons::INFO, p.text_weak, reason.clone(), p.text_weak),
                        None => (icons::CHECK_CIRCLE, p.success, self.ready_summary(), p.text),
                    };
                    ui.label(RichText::new(glyph).size(20.0).color(color));
                    // One line in the room the folder buttons leave; the full
                    // sentence is a tooltip when it is cut short.
                    let picker = if blocker.is_none() {
                        self.output_dir_picker_width(ui) + ui.spacing().item_spacing.x
                    } else {
                        0.0
                    };
                    ui.scope(|ui| {
                        ui.set_max_width((ui.available_width() - picker).max(60.0));
                        ui.add(Label::new(RichText::new(&text).color(text_color)).truncate())
                            .on_hover_text(&text);
                    });
                    if blocker.is_none() {
                        self.output_dir_picker(ui);
                    }
                });
            });
        });
    }

    fn primary_action(&self) -> (&'static str, &'static str) {
        match self.tool {
            Tool::Record | Tool::RecordAudio => (icons::RECORD, tr("action.start_recording")),
            Tool::Screenshot => (icons::CAMERA, tr("action.take_screenshot")),
            Tool::Download => (icons::DOWNLOAD, tr("action.download")),
            _ => (icons::LIST_PLUS, tr("action.enqueue")),
        }
    }

    /// What the window bar shows: the open tool, search results, Favorites or
    /// the category. Empty only if there is nothing better than the app name.
    fn page_title(&self) -> String {
        if self.in_editor {
            self.tool_title()
        } else if !self.search.trim().is_empty() {
            tr("grid.results").to_owned()
        } else if self.show_favorites {
            tr("favorites.title").to_owned()
        } else {
            self.category.label().to_owned()
        }
    }

    fn tool_title(&self) -> String {
        match self.tool {
            Tool::ToVideo(_) | Tool::ToAudio(_) | Tool::ToImage(_) => {
                trf("title.convert_to", &[("format", &self.tool.label())])
            }
            tool => tool.label().to_owned(),
        }
    }

    /// The web-address box with a Paste button beside it.
    fn url_input(&mut self, ui: &mut egui::Ui) {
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

    // ── Link details (video downloader) ─────────────────────────────────

    /// Looks up a pasted link once typing pauses, and collects the answers.
    fn poll_link(&mut self, ctx: &egui::Context) {
        if !self.in_editor || self.tool != Tool::Download {
            return;
        }
        let url = self.url.trim().to_owned();
        let playlist = self.settings.options.download.playlist;
        let cookies_file = self.settings.options.download.cookies_file.clone();
        let Some(ytdlp) = self.toolbox.get(External::YtDlp).map(Path::to_path_buf) else {
            self.link = None;
            return;
        };
        if !docs::is_web_url(&url) {
            self.link = None;
            return;
        }
        let current = self.link.as_ref().is_some_and(|l| {
            l.url == url && l.playlist == playlist && l.cookies_file == cookies_file
        });
        if !current {
            let waited = self.url_edited.map_or(LINK_LOOKUP_DELAY, |t| t.elapsed());
            if waited < LINK_LOOKUP_DELAY {
                ctx.request_repaint_after(LINK_LOOKUP_DELAY - waited);
                return;
            }
            let (tx, rx) = mpsc::channel();
            let (thread_url, thread_ctx) = (url.clone(), ctx.clone());
            let thread_cookies = cookies_file.clone();
            std::thread::spawn(move || {
                let _ = tx.send(download::fetch_info(
                    &ytdlp,
                    &thread_url,
                    playlist,
                    &thread_cookies,
                ));
                thread_ctx.request_repaint();
            });
            self.link = Some(LinkPreview {
                url,
                playlist,
                cookies_file,
                state: LinkState::Loading(rx),
                thumbnail: None,
                thumbnail_rx: None,
            });
            return;
        }
        let Some(link) = &mut self.link else { return };
        if let LinkState::Loading(rx) = &link.state {
            match rx.try_recv() {
                Ok(Ok(info)) => {
                    if let Some(thumb) = info.thumbnail.clone() {
                        let (tx, rx) = mpsc::channel();
                        let thread_ctx = ctx.clone();
                        std::thread::spawn(move || {
                            let _ = tx.send(download::fetch_thumbnail(&thumb));
                            thread_ctx.request_repaint();
                        });
                        link.thumbnail_rx = Some(rx);
                    }
                    link.state = LinkState::Ready(info);
                }
                Ok(Err(message)) => link.state = LinkState::Failed(message),
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    link.state = LinkState::Failed(tr("download.info_failed").to_owned());
                }
            }
        }
        if let Some(rx) = &link.thumbnail_rx
            && let Ok(result) = rx.try_recv()
        {
            link.thumbnail_rx = None;
            match result {
                Ok(image) => {
                    let size = [image.width() as usize, image.height() as usize];
                    let pixels = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
                    link.thumbnail = Some(ctx.load_texture(
                        "link_thumbnail",
                        pixels,
                        egui::TextureOptions::LINEAR,
                    ));
                }
                Err(e) => tracing::debug!(error = %e, "thumbnail unavailable"),
            }
        }
    }

    /// The link's thumbnail, title, channel, length and best quality.
    fn link_card(&self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        let Some(link) = &self.link else {
            if self.toolbox.get(External::YtDlp).is_some() {
                ui.label(RichText::new(tr("download.paste_hint")).color(p.text_weak));
            }
            return;
        };
        egui::Frame::new()
            .fill(p.sunken)
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                match &link.state {
                    LinkState::Loading(_) => {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new());
                            ui.label(RichText::new(tr("download.looking_up")).color(p.text_weak));
                        });
                    }
                    LinkState::Failed(message) => {
                        widgets::chip(ui, icons::WARNING, tr("download.lookup_failed"), p.warning);
                        ui.add(
                            Label::new(RichText::new(message).small().color(p.text_weak)).wrap(),
                        );
                    }
                    LinkState::Ready(info) => {
                        let thumb_width = (ui.available_width() * 0.42).min(THUMBNAIL_WIDTH);
                        let thumb = egui::vec2(thumb_width, thumb_width * 9.0 / 16.0);
                        ui.horizontal_top(|ui| {
                            let (rect, _) = ui.allocate_exact_size(thumb, egui::Sense::hover());
                            match &link.thumbnail {
                                Some(texture) => {
                                    ui.painter().image(
                                        texture.id(),
                                        rect,
                                        egui::Rect::from_min_max(
                                            egui::Pos2::ZERO,
                                            egui::pos2(1.0, 1.0),
                                        ),
                                        egui::Color32::WHITE,
                                    );
                                }
                                None => {
                                    ui.painter().rect_filled(
                                        rect,
                                        CornerRadius::same(6),
                                        p.control,
                                    );
                                    ui.painter().text(
                                        rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        icons::PLAY,
                                        egui::FontId::proportional(26.0),
                                        p.text_weak,
                                    );
                                }
                            }
                            dir::vertical(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                ui.add(Label::new(RichText::new(&info.title).strong()).wrap());
                                let by: Vec<&str> = [info.channel.as_deref(), info.site.as_deref()]
                                    .into_iter()
                                    .flatten()
                                    .collect();
                                if !by.is_empty() {
                                    ui.label(
                                        RichText::new(by.join(" · ")).small().color(p.text_weak),
                                    );
                                }
                                ui.horizontal_wrapped(|ui| {
                                    if let Some(count) = info.playlist_count {
                                        widgets::chip(
                                            ui,
                                            icons::LIST_PLUS,
                                            &trf("download.playlist_count", &[("count", &count)]),
                                            p.accent,
                                        );
                                    }
                                    if let Some(secs) = info.duration {
                                        widgets::chip(
                                            ui,
                                            icons::PLAY,
                                            &download::clock(secs),
                                            p.text_weak,
                                        );
                                    }
                                    if let Some(h) = info.max_height {
                                        widgets::chip(
                                            ui,
                                            icons::EYE,
                                            &trf("download.up_to", &[("height", &h)]),
                                            p.success,
                                        );
                                    }
                                });
                            });
                        });
                    }
                }
            });
    }

    /// The add buttons, then the files, or a drop zone while there are none.
    /// With `fill`, the list or drop zone uses all the remaining height.
    fn file_list(&mut self, ui: &mut egui::Ui, fill: bool) {
        let kind = self.tool.input_kind();
        let p = theme::palette(ui);
        let hovering = ui.input(|i| !i.raw.hovered_files.is_empty());
        let roles = slot_roles(self.tool);
        self.add_buttons(ui);
        ui.add_space(8.0);
        let (drop_height, list_height) = if fill {
            let left = (ui.available_height() - 6.0).max(MIN_DROP_HEIGHT);
            (left, left)
        } else {
            (STACKED_DROP_HEIGHT, STACKED_LIST_HEIGHT)
        };
        if self.files.is_empty() && roles.is_none() {
            let (icon, title) = if kind.picks_folders() {
                (icons::FOLDER_PLUS, tr("drop.title_folders"))
            } else {
                (icons::FILE_PLUS, tr("drop.title"))
            };
            if widgets::drop_zone(
                ui,
                icon,
                title,
                tr("drop.subtitle"),
                &formats_line(kind),
                hovering,
                drop_height,
            )
            .on_hover_text(ui.ctx().format_shortcut(&ADD_FILES))
            .clicked()
            {
                self.pick_files(ui.ctx());
            }
            return;
        }

        let glow = ui
            .ctx()
            .animate_bool_with_time(Id::unique("drop_glow"), hovering, MOTION);
        let probeable = matches!(kind, InputKind::Media | InputKind::Slides)
            && self.toolbox.get(External::Ffmpeg).is_some();
        let inline = self.preview_mode().is_some();
        let row = RowContext {
            count: self.files.len(),
            ordered: !matches!(self.tool.arity(), InputArity::EachFile),
            probeable,
            eye: probeable && (previewable(self.tool) || (inline && self.files.len() > 1)),
            selected: (inline && self.files.len() > 1).then_some(self.preview_index),
        };
        let mut action = None;
        egui::Frame::new()
            .stroke(Stroke::new(1.5, p.accent.gamma_multiply(glow)))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(2))
            .show(ui, |ui| {
                theme::page_scroll()
                    .id_salt("file_list")
                    .max_height(list_height)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        for (i, path) in self.files.iter().enumerate() {
                            let role = roles.and_then(|r| r.get(i).copied());
                            if let Some(a) = self.file_row(ui, i, path, role, &row) {
                                action = Some(a);
                            }
                        }
                        if let Some(roles) = roles {
                            for (i, role) in roles.iter().enumerate().skip(self.files.len()) {
                                if empty_slot(ui, i + 1, role) {
                                    action = Some(FileAction::Add);
                                }
                            }
                        }
                    });
            });
        match action {
            Some(FileAction::Remove(i)) => {
                self.files.remove(i);
            }
            Some(FileAction::Swap(a, b)) => self.files.swap(a, b),
            Some(FileAction::Info(i)) => self.show_media_info(i, ui.ctx()),
            Some(FileAction::Preview(i)) if inline => self.preview_index = i,
            Some(FileAction::Preview(i)) => self.open_preview(i, ui.ctx()),
            Some(FileAction::Add) => self.pick_files(ui.ctx()),
            None => {}
        }
    }

    /// "Add more", "Add folder", "Clear list" and a short summary of the list.
    fn add_buttons(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui);
        let kind = self.tool.input_kind();
        let has_files = !self.files.is_empty();
        let label = match (kind.picks_folders(), has_files) {
            (true, false) => tr("action.add_folders"),
            (true, true) => tr("action.add_more_folders"),
            (false, false) => tr("action.add_files"),
            (false, true) => tr("action.add_more"),
        };
        // When the labelled buttons don't fit (narrow panel, or a language with
        // longer words), the secondary ones show only their icon. A row wider
        // than its panel would push the panel beside it off the window.
        let mut buttons = vec![(icons::PLUS, label)];
        if kind == InputKind::Disc {
            buttons.push((icons::DISC, tr("action.add_iso")));
        }
        if !kind.picks_folders() {
            buttons.push((icons::FOLDER_PLUS, tr("action.add_folder_scan")));
        }
        if has_files {
            buttons.push((icons::BROOM, tr("action.clear")));
        }
        let full_width: f32 = buttons
            .iter()
            .map(|(icon, text)| widgets::button_width(ui, Some(icon), text, Size::Regular))
            .sum::<f32>()
            + ui.spacing().item_spacing.x * buttons.len().saturating_sub(1) as f32;
        let compact = ui.available_width() < full_width;
        let text = |label: &'static str| if compact { "" } else { label };
        ui.horizontal(|ui| {
            {
                if widgets::button(ui, Some(icons::PLUS), label, Kind::Secondary, Size::Regular)
                    .on_hover_text(ui.ctx().format_shortcut(&ADD_FILES))
                    .clicked()
                {
                    self.pick_files(ui.ctx());
                }
            }
            if kind == InputKind::Disc
                && widgets::button(
                    ui,
                    Some(icons::DISC),
                    tr("action.add_iso"),
                    Kind::Secondary,
                    Size::Regular,
                )
                .clicked()
            {
                self.pick_iso_files(ui.ctx());
            }
            if !kind.picks_folders()
                && widgets::button(
                    ui,
                    Some(icons::FOLDER_PLUS),
                    text(tr("action.add_folder_scan")),
                    Kind::Ghost,
                    Size::Regular,
                )
                .on_hover_text(format!(
                    "{}\n{}",
                    tr("action.add_folder_scan"),
                    tr("hint.add_folder_scan")
                ))
                .clicked()
            {
                self.add_folder(ui.ctx());
            }
            if has_files
                && widgets::button(
                    ui,
                    Some(icons::BROOM),
                    text(tr("action.clear")),
                    Kind::Ghost,
                    Size::Regular,
                )
                .on_hover_text(tr("action.clear"))
                .clicked()
            {
                self.files.clear();
                self.invalidate_input_picker();
            }
        });
        if has_files {
            ui.label(
                RichText::new(self.list_summary())
                    .small()
                    .color(p.text_weak),
            );
        }
    }

    /// "3 files · 12:30 in total" (the length only once every file is known).
    fn list_summary(&self) -> String {
        let count = trf("files.count", &[("count", &self.files.len())]);
        let total: Option<f64> = self
            .files
            .iter()
            .map(|f| self.details.get(f).and_then(|d| d.duration))
            .sum();
        match total {
            Some(secs) if self.files.len() > 1 => format!(
                "{count} · {}",
                trf(
                    "files.total_length",
                    &[("length", &clock(Duration::from_secs_f64(secs)))]
                )
            ),
            _ => count,
        }
    }

    /// One file in the list: its kind, name, size and length, and its actions.
    fn file_row(
        &self,
        ui: &mut egui::Ui,
        i: usize,
        path: &Path,
        role: Option<&str>,
        row: &RowContext,
    ) -> Option<FileAction> {
        let p = theme::palette(ui);
        let mut action = None;
        let fill = if row.selected == Some(i) {
            p.sunken.lerp_to_gamma(p.accent, 0.14)
        } else {
            p.sunken
        };
        egui::Frame::new()
            .fill(fill)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if row.ordered {
                        position_badge(ui, i + 1);
                    }
                    widgets::icon_tile(
                        ui,
                        file_art(path, self.tool.input_kind()),
                        FILE_TILE,
                        false,
                    );
                    ui.with_layout(dir::trailing(Align::Center), |ui| {
                        let mut small = |icon, hint: &str, enabled, then: FileAction| {
                            if ui
                                .add_enabled_ui(enabled, |ui| {
                                    widgets::icon_button(ui, icon, hint, Kind::Ghost, Size::Small)
                                })
                                .inner
                                .on_disabled_hover_text(hint)
                                .clicked()
                            {
                                action = Some(then);
                            }
                        };
                        small(icons::X, tr("action.remove"), true, FileAction::Remove(i));
                        if row.ordered {
                            small(
                                icons::CARET_DOWN,
                                tr("action.move_down"),
                                i + 1 < row.count,
                                FileAction::Swap(i, i + 1),
                            );
                            small(
                                icons::CARET_UP,
                                tr("action.move_up"),
                                i > 0,
                                FileAction::Swap(i, i.saturating_sub(1)),
                            );
                        }
                        if row.probeable {
                            small(
                                icons::INFO,
                                tr("action.media_info"),
                                true,
                                FileAction::Info(i),
                            );
                        }
                        if row.eye {
                            let hint = if row.selected.is_some() {
                                tr("action.show_in_preview")
                            } else {
                                tr("action.preview")
                            };
                            small(icons::EYE, hint, true, FileAction::Preview(i));
                        }
                        ui.with_layout(dir::leading(Align::Center), |ui| {
                            dir::vertical(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                if let Some(role) = role {
                                    ui.label(RichText::new(role).small().strong().color(p.accent));
                                }
                                ui.add(
                                    Label::new(RichText::new(file_name(path)).strong()).truncate(),
                                )
                                .on_hover_text(path.display().to_string());
                                let detail = self.file_detail(path);
                                if !detail.is_empty() {
                                    ui.label(RichText::new(detail).small().color(p.text_weak));
                                }
                            });
                        });
                    });
                });
            });
        action
    }

    /// "12.4 MB · 3:24" for a file, as far as it is known.
    fn file_detail(&self, path: &Path) -> String {
        let Some(details) = self.details.get(path) else {
            return String::new();
        };
        let mut parts = Vec::new();
        if let Some(bytes) = details.bytes {
            parts.push(human_size(bytes));
        }
        if let Some(secs) = details.duration {
            parts.push(clock(Duration::from_secs_f64(secs)));
        }
        parts.join(" · ")
    }

    fn open_preview(&mut self, index: usize, ctx: &egui::Context) {
        if let (Some(ffmpeg), Some(path)) =
            (self.toolbox.get(External::Ffmpeg), self.files.get(index))
        {
            self.preview = Some(Preview::open(path.clone(), ffmpeg.to_path_buf(), ctx));
        }
    }

    fn preview_window(&mut self, ctx: &egui::Context) {
        if self.preview_mode().is_some() {
            return;
        }
        let Some(preview) = &mut self.preview else {
            return;
        };
        let opts = &mut self.settings.options;
        let mut crop = opts.edit.crop.take();
        let open = preview.show(ctx, &mut opts.edit, &mut crop);
        opts.edit.crop = crop;
        if !open {
            self.preview = None;
        }
    }

    fn show_media_info(&mut self, index: usize, ctx: &egui::Context) {
        if let (Some(ffmpeg), Some(path)) =
            (self.toolbox.get(External::Ffmpeg), self.files.get(index))
        {
            self.media_info = Some(start_media_info(ffmpeg, path, ctx));
        }
    }

    fn media_info_page(&mut self, ui: &mut egui::Ui) {
        self.add_buttons(ui);
        if self.files.is_empty() {
            self.media_inspector = None;
            self.inspected_path = None;
            ui.add_space(12.0);
            ui.label(tr("info.choose_file"));
            return;
        }
        ui.add_space(12.0);
        self.preview_index = self.preview_index.min(self.files.len() - 1);
        let mut rescan = false;
        ui.horizontal_wrapped(|ui| {
            ComboBox::from_id_salt("inspected_file")
                .selected_text(crate::probe::display_tag(&file_name(
                    &self.files[self.preview_index],
                )))
                .width(ui.available_width().min(440.0))
                .show_ui(ui, |ui| {
                    for (index, path) in self.files.iter().enumerate() {
                        ui.selectable_value(
                            &mut self.preview_index,
                            index,
                            crate::probe::display_tag(&file_name(path)),
                        );
                    }
                });
            rescan = widgets::button(
                ui,
                Some(icons::ARROW_CLOCKWISE),
                tr("action.rescan"),
                Kind::Secondary,
                Size::Small,
            )
            .clicked();
        });
        let path = self.files[self.preview_index].clone();
        if rescan || self.inspected_path.as_ref() != Some(&path) {
            self.media_inspector = self
                .toolbox
                .get(External::Ffmpeg)
                .map(|ffmpeg| start_media_info(ffmpeg, &path, ui.ctx()));
            self.inspected_path = Some(path);
        }
        if let Some(dialog) = self.media_inspector.as_mut() {
            if let Ok(result) = dialog.rx.try_recv() {
                dialog.result = Some(result);
            }
            ui.add_space(12.0);
            theme::page_scroll()
                .id_salt("inspector_body")
                .show(ui, |ui| {
                    media_info_contents(ui, dialog);
                });
        } else {
            ui.label(tr("info.failed"));
        }
    }

    /// Starts finding the recorder's devices, or picks up what was found.
    fn poll_capture_devices(&mut self, ctx: &egui::Context) {
        if self.capture_devices.is_some() {
            return;
        }
        if let Some(rx) = &self.capture_rx {
            if let Ok(devices) = rx.try_recv() {
                self.capture_devices = Some(devices);
                self.capture_rx = None;
            }
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ffmpeg = self.toolbox.get(External::Ffmpeg).map(Path::to_path_buf);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(capture::detect(ffmpeg.as_deref()));
            ctx.request_repaint();
        });
        self.capture_rx = Some(rx);
    }

    /// Shows the controls for the selected tool and updates its saved options.
    fn options_ui(&mut self, ui: &mut egui::Ui) {
        let tool = self.tool;
        if matches!(tool, Tool::Record | Tool::RecordAudio | Tool::Screenshot) {
            self.poll_capture_devices(ui.ctx());
        }
        let mut configure_format = None;
        let has_ffmpeg = self.toolbox.get(External::Ffmpeg).is_some();
        let opts = &mut self.settings.options;
        match tool {
            Tool::Slideshow => {
                row(ui, tr("slideshow.photo_duration"), |ui| {
                    ui.add(
                        DragValue::new(&mut opts.slide_duration)
                            .range(1.0..=60.0)
                            .speed(0.1)
                            .suffix(" s"),
                    );
                });
                row(ui, tr("slideshow.transition"), |ui| {
                    combo(
                        ui,
                        "slide_transition",
                        &mut opts.slide_transition,
                        &SlideTransition::ALL,
                        |t| t.label().to_owned(),
                    );
                });
                if opts.slide_transition != SlideTransition::Cut {
                    row(ui, tr("slideshow.transition_duration"), |ui| {
                        ui.add(
                            DragValue::new(&mut opts.slide_transition_duration)
                                .range(0.1..=5.0)
                                .speed(0.1)
                                .suffix(" s"),
                        );
                    });
                }
                ui.label(tr("slideshow.details"));
                quality_row(ui, &mut opts.quality);
            }
            Tool::ToVideo(_) | Tool::JoinVideo | Tool::VideoMix => {
                quality_row(ui, &mut opts.quality);
                resolution_row(ui, &mut opts.resolution);
            }
            Tool::ToAudio(_) | Tool::Rotate | Tool::Speed | Tool::Delogo | Tool::PdfCompress => {
                quality_row(ui, &mut opts.quality);
            }
            Tool::ToImage(format) => {
                let preset = opts.image_presets.get(&format).copied();
                let summary = preset.map_or_else(
                    || tr("image_preset.none").to_owned(),
                    |p| image_preset_summary(p, quality_applies(format, has_ffmpeg)),
                );
                row_hint(ui, tr("image_preset.row"), &summary, |ui| {
                    if widgets::button(
                        ui,
                        Some(icons::SLIDERS),
                        tr("image_preset.configure"),
                        Kind::Secondary,
                        Size::Small,
                    )
                    .clicked()
                    {
                        configure_format = Some(format);
                    }
                });
                // A format preset sets quality and size itself.
                if preset.is_none() {
                    quality_row(ui, &mut opts.quality);
                }
                image_rows(ui, opts, preset.is_none());
                watermark_row(ui, &mut opts.edit, "image_wm_corner");
            }
            Tool::ImagesToPdf => {
                quality_row(ui, &mut opts.quality);
                image_rows(ui, opts, true);
                watermark_row(ui, &mut opts.edit, "image_wm_corner");
            }
            Tool::ToDevice(device) => {
                let p = device.profile();
                row(ui, tr("option.profile"), |ui| {
                    ui.label(trf(
                        "device.summary",
                        &[
                            ("w", &p.max_width),
                            ("h", &p.max_height),
                            ("profile", &p.profile),
                            ("kbps", &p.max_kbps),
                        ],
                    ));
                });
                quality_row(ui, &mut opts.quality);
            }
            Tool::BluRayToVideo => {
                disc_video_rows(ui, opts);
            }
            Tool::Crop => {
                row_hint(ui, tr("option.crop"), tr("hint.rect_exact"), |ui| {
                    let mut rect = opts.edit.crop.unwrap_or_default();
                    rect_editor(ui, &mut rect);
                    opts.edit.crop = Some(rect);
                });
                quality_row(ui, &mut opts.quality);
            }
            Tool::AddSubtitles => {
                row_hint(
                    ui,
                    tr("option.match_subtitles"),
                    tr("hint.match_subtitles"),
                    |ui| {
                        widgets::switch(ui, &mut opts.edit.match_subtitles);
                    },
                );
                if !opts.edit.match_subtitles {
                    row(ui, tr("option.subtitle_file"), |ui| {
                        file_slot(
                            ui,
                            SUBTITLE,
                            &mut opts.edit.subtitle,
                            &["srt", "ass", "ssa", "vtt"],
                        );
                    });
                }
            }
            Tool::JoinAudio | Tool::AudioMix => {
                quality_row(ui, &mut opts.quality);
                row(ui, tr("option.output_format"), |ui| {
                    combo(
                        ui,
                        "join_audio",
                        &mut opts.join_audio_format,
                        &AudioFormat::ALL,
                        |f| f.label().to_owned(),
                    );
                });
            }
            Tool::Split => {
                row(ui, tr("option.split_mode"), |ui| {
                    widgets::segmented(
                        ui,
                        &mut opts.split_by_parts,
                        &[
                            (false, tr("option.split_by_time")),
                            (true, tr("option.split_by_parts")),
                        ],
                    );
                });
                if opts.split_by_parts {
                    row(ui, tr("option.parts"), |ui| {
                        ui.add(
                            DragValue::new(&mut opts.split_parts)
                                .range(2..=options::MAX_SPLIT_PARTS),
                        );
                    });
                } else {
                    row(ui, tr("option.segment_length"), |ui| {
                        ui.add(
                            DragValue::new(&mut opts.split_secs)
                                .range(options::MIN_SPLIT_SECS..=86_400.0)
                                .suffix(" s"),
                        );
                    });
                }
            }
            Tool::Compress => {
                row_hint(ui, tr("option.target_size"), tr("hint.target_size"), |ui| {
                    ui.add(
                        DragValue::new(&mut opts.target_size_mb)
                            .range(options::MIN_TARGET_MB..=options::MAX_TARGET_MB)
                            .suffix(" MB"),
                    );
                });
                resolution_row(ui, &mut opts.resolution);
            }
            Tool::ExtractFrames => {
                let hint = match opts.frame_mode {
                    FrameMode::Times => tr("frames.mode_times_hint"),
                    _ => tr("frames.range_hint"),
                };
                row_hint(ui, tr("frames.which"), hint, |ui| {
                    let choices = FrameMode::ALL.map(|m| (m, m.label()));
                    widgets::segmented(ui, &mut opts.frame_mode, &choices);
                });
                match opts.frame_mode {
                    FrameMode::Interval => {
                        row(ui, tr("option.interval"), |ui| {
                            ui.add(
                                DragValue::new(&mut opts.frame_interval_s)
                                    .range(
                                        options::MIN_FRAME_INTERVAL_S
                                            ..=options::MAX_FRAME_INTERVAL_S,
                                    )
                                    .speed(0.1)
                                    .suffix(" s"),
                            );
                        });
                    }
                    FrameMode::All => {}
                    FrameMode::Times => frame_times_rows(
                        ui,
                        &mut opts.frame_times,
                        &mut self.frame_times_text,
                        &mut self.frame_times_error,
                    ),
                }
                row(ui, tr("option.output_format"), |ui| {
                    combo(
                        ui,
                        "frame_format",
                        &mut opts.frame_format,
                        &[
                            ImageFormat::Jpeg,
                            ImageFormat::Png,
                            ImageFormat::Webp,
                            ImageFormat::Bmp,
                        ],
                        |f| f.label().to_owned(),
                    );
                });
            }
            tool if tool_options::supports(tool) => tool_options::show(ui, tool, opts),
            Tool::Volume => volume_row(ui, &mut opts.audio.volume_db),
            Tool::PdfToImages => {
                row(ui, tr("option.dpi"), |ui| {
                    ui.add(
                        DragValue::new(&mut opts.pdf_dpi)
                            .range(options::MIN_PDF_DPI..=options::MAX_PDF_DPI),
                    );
                });
                row(ui, tr("option.output_format"), |ui| {
                    combo(
                        ui,
                        "pdf_format",
                        &mut opts.pdf_image_format,
                        &[ImageFormat::Png, ImageFormat::Jpeg],
                        |f| f.label().to_owned(),
                    );
                });
            }
            Tool::DvdToVideo => {
                row(ui, tr("option.dvd_title"), |ui| {
                    ui.add(DragValue::new(&mut opts.dvd_title).range(0..=99))
                        .on_hover_text(tr("hint.dvd_title"));
                });
                disc_video_rows(ui, opts);
            }
            Tool::CdToAudio => {
                row(ui, tr("option.output_format"), |ui| {
                    combo(
                        ui,
                        "cd_format",
                        &mut opts.cd_audio_format,
                        &[
                            AudioFormat::Mp3,
                            AudioFormat::Flac,
                            AudioFormat::Wav,
                            AudioFormat::Ogg,
                            AudioFormat::M4a,
                            AudioFormat::Opus,
                        ],
                        |f| f.label().to_owned(),
                    );
                });
                quality_row(ui, &mut opts.quality);
            }
            Tool::FolderToIso => {
                row(ui, tr("option.volume_label"), |ui| {
                    ui.add(
                        TextEdit::singleline(&mut opts.iso_label)
                            .char_limit(32)
                            .desired_width(160.0),
                    );
                });
            }
            Tool::IsoToCso => {
                row(ui, tr("option.compression"), |ui| {
                    theme::slider(
                        ui,
                        Slider::new(&mut opts.cso_level, 1..=options::MAX_CSO_LEVEL),
                    );
                });
            }
            Tool::Download => {
                let best = match self.link.as_ref().map(|l| &l.state) {
                    Some(LinkState::Ready(info)) => info.max_height,
                    _ => None,
                };
                download_rows(ui, &mut opts.download, best);
            }
            Tool::Record => {
                record_rows(ui, &mut opts.record, self.capture_devices.as_ref(), false);
            }
            Tool::RecordAudio => {
                record_rows(
                    ui,
                    &mut opts.sound_record,
                    self.capture_devices.as_ref(),
                    true,
                );
                row(ui, tr("option.output_format"), |ui| {
                    combo(
                        ui,
                        "sound_format",
                        &mut opts.sound_format,
                        &[
                            AudioFormat::Mp3,
                            AudioFormat::Wav,
                            AudioFormat::Flac,
                            AudioFormat::Ogg,
                            AudioFormat::Opus,
                            AudioFormat::M4a,
                        ],
                        |f| f.label().to_owned(),
                    );
                });
            }
            Tool::Screenshot => {
                screenshot_rows(ui, &mut opts.screenshot, self.capture_devices.as_ref());
            }
            // The tools `has_options` lists have nothing to set.
            _ => {}
        }
        if tool == Tool::Speed {
            row_hint(ui, tr("option.speed"), tr("hint.speed"), |ui| {
                theme::slider(
                    ui,
                    Slider::new(&mut opts.speed, options::MIN_SPEED..=options::MAX_SPEED)
                        .suffix("×")
                        .step_by(0.05),
                );
            });
        }
        if tool == Tool::VideoMix {
            row(ui, tr("option.layout"), |ui| {
                let choices = MixLayout::ALL.map(|l| (l, l.label()));
                widgets::segmented(ui, &mut opts.mix_layout, &choices);
            });
        }
        if tool == Tool::Delogo {
            row_hint(ui, tr("option.logo_area"), tr("hint.rect_exact"), |ui| {
                rect_editor(ui, &mut opts.delogo)
            });
        }
        if let Some(format) = configure_format {
            self.open_image_preset(format);
        }
    }

    /// Opens Configure Preset for `format`, starting from its preset or, when
    /// it has none, from the current shared settings.
    fn open_image_preset(&mut self, format: ImageFormat) {
        let opts = &self.settings.options;
        let existing = opts.image_presets.get(&format).copied();
        let preset = existing.unwrap_or(options::ImageFormatPreset {
            quality: opts.quality.pick(92, 82, 65),
            max_width: opts.image_max_side,
        });
        self.image_preset_dialog = Some(ImagePresetDialog {
            format,
            preset,
            existed: existing.is_some(),
        });
    }

    /// The Configure Preset box: quality and maximum width for one image format.
    fn image_preset_window(&mut self, ctx: &egui::Context) {
        enum Outcome {
            Save,
            Remove,
        }
        let Some(dialog) = &mut self.image_preset_dialog else {
            return;
        };
        let width = (ctx.content_rect().width() - 64.0).clamp(1.0, 440.0);
        let format = dialog.format;
        let adjustable = quality_applies(format, self.toolbox.get(External::Ffmpeg).is_some());
        let mut outcome = None;
        let modal = dialog_box(ctx, "image_preset_dialog").show(ctx, |ui| {
            ui.set_width(width);
            dir::vertical(ui, |ui| {
                ui.heading(trf("image_preset.title", &[("format", &format.label())]));
                ui.add_space(4.0);
                let hint = if adjustable {
                    trf("image_preset.hint", &[("format", &format.label())])
                } else if format.has_quality() {
                    // Without ffmpeg, WebP is written by the lossless native encoder.
                    trf("image_preset.no_encoder", &[("format", &format.label())])
                } else {
                    trf("image_preset.lossless", &[("format", &format.label())])
                };
                ui.add(Label::new(RichText::new(hint).color(theme::palette(ui).text_weak)).wrap());
                ui.add_space(10.0);
                if adjustable {
                    row_hint(
                        ui,
                        tr("option.quality"),
                        tr("image_preset.quality_hint"),
                        |ui| {
                            theme::slider(
                                ui,
                                Slider::new(
                                    &mut dialog.preset.quality,
                                    options::MIN_IMAGE_QUALITY..=options::MAX_IMAGE_QUALITY,
                                ),
                            );
                        },
                    );
                }
                row_hint(
                    ui,
                    tr("image_preset.max_width"),
                    tr("image_preset.max_width_hint"),
                    |ui| {
                        optional_number(
                            ui,
                            &mut dialog.preset.max_width,
                            1920,
                            options::MIN_IMAGE_SIDE..=options::MAX_IMAGE_SIDE,
                            " px",
                            tr("option.original"),
                        );
                    },
                );
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if dialog.existed
                        && widgets::button(
                            ui,
                            None,
                            tr("image_preset.remove"),
                            Kind::Ghost,
                            Size::Regular,
                        )
                        .clicked()
                    {
                        outcome = Some(Outcome::Remove);
                    }
                    ui.with_layout(dir::trailing(Align::Center), |ui| {
                        if widgets::button(
                            ui,
                            None,
                            tr("action.save"),
                            Kind::Primary,
                            Size::Regular,
                        )
                        .clicked()
                        {
                            outcome = Some(Outcome::Save);
                        }
                        if widgets::button(
                            ui,
                            None,
                            tr("action.cancel"),
                            Kind::Secondary,
                            Size::Regular,
                        )
                        .clicked()
                        {
                            ui.close();
                        }
                    });
                });
            });
        });
        match outcome {
            Some(Outcome::Save) => {
                let dialog = self.image_preset_dialog.take().expect("open");
                self.settings
                    .options
                    .image_presets
                    .insert(format, dialog.preset.clamped());
                self.toasts.push(
                    ToastKind::Success,
                    trf("image_preset.saved", &[("format", &format.label())]),
                );
            }
            Some(Outcome::Remove) => {
                self.image_preset_dialog = None;
                self.settings.options.image_presets.remove(&format);
                self.toasts.push(
                    ToastKind::Success,
                    trf("image_preset.removed", &[("format", &format.label())]),
                );
            }
            None if modal.should_close() => self.image_preset_dialog = None,
            None => {}
        }
    }

    fn advanced_video(&mut self, ui: &mut egui::Ui, format: VideoFormat) {
        let toolbox = &self.toolbox;
        let opts = &mut self.settings.options;
        widgets::collapsible_section(
            ui,
            "adv_video",
            Some(icons::SLIDERS),
            tr("section.output_settings"),
            None,
            |ui| {
                // The section's card holds the rows; no card of their own.
                {
                    let choices = format.encoder_choices();
                    if choices.len() > 1 {
                        row(ui, tr("option.codec"), |ui| {
                            combo(ui, "codec", &mut opts.video.encoder, choices, |e| {
                                e.label().to_owned()
                            });
                        });
                        row(ui, tr("option.hardware"), |ui| {
                            let available: Vec<HwAccel> = HwAccel::ALL
                                .into_iter()
                                .filter(|hw| {
                                    hw.suffix()
                                        .is_none_or(|s| toolbox.has_encoder(&format!("h264_{s}")))
                                })
                                .collect();
                            combo(ui, "hw", &mut opts.video.hw, &available, |h| {
                                h.label().to_owned()
                            });
                        });
                    }
                    row(ui, tr("option.video_bitrate"), |ui| {
                        optional_number(
                            ui,
                            &mut opts.video.bitrate_kbps,
                            4000,
                            100..=options::MAX_VIDEO_KBPS,
                            " kb/s",
                            tr("option.auto_quality"),
                        );
                    });
                    row(ui, tr("option.hw_decode_on"), |ui| {
                        widgets::switch(ui, &mut opts.video.hw_decode);
                    });
                    row(ui, tr("option.fps"), |ui| {
                        let mut choices: Vec<Option<u32>> = vec![None];
                        choices.extend(options::FRAME_RATES.map(Some));
                        combo(ui, "fps", &mut opts.video.fps, &choices, |f| {
                            f.map_or_else(|| tr("option.original").to_owned(), |n| n.to_string())
                        });
                    });
                }
                if !format.is_animation() {
                    audio_rows(ui, &mut opts.audio, true);
                }
            },
        );
    }

    fn advanced_audio(&mut self, ui: &mut egui::Ui, lossy: bool) {
        let opts = &mut self.settings.options;
        widgets::collapsible_section(
            ui,
            "adv_audio",
            Some(icons::SLIDERS),
            tr("section.output_settings"),
            None,
            |ui| audio_rows(ui, &mut opts.audio, lossy),
        );
    }

    fn edit_panel(&mut self, ui: &mut egui::Ui, video: bool) {
        let edit = &mut self.settings.options.edit;
        widgets::collapsible_section(
            ui,
            "edit_panel",
            Some(icons::SCISSORS),
            tr("section.edit"),
            None,
            |ui| {
                egui::Frame::new()
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(icons::INFO).color(theme::palette(ui).accent));
                            ui.label(RichText::new(tr("hint.edit_applies")).weak());
                        });
                    });
                trim_rows(ui, edit);
                if video {
                    row(ui, tr("option.crop"), |ui| {
                        let mut on = edit.crop.is_some();
                        dir::checkbox(ui, &mut on, "");
                        let mut rect = edit.crop.unwrap_or_default();
                        if on {
                            rect_editor(ui, &mut rect);
                        }
                        edit.crop = on.then_some(rect);
                    });
                    row(ui, tr("option.rotation"), |ui| {
                        let mut choices: Vec<Option<Rotation>> = vec![None];
                        choices.extend(Rotation::ALL.map(Some));
                        combo(ui, "edit_rotation", &mut edit.rotation, &choices, |r| {
                            r.map_or_else(
                                || tr("option.none_short").to_owned(),
                                |r| r.label().to_owned(),
                            )
                        });
                    });
                    row(ui, tr("option.subtitles"), |ui| {
                        file_slot(
                            ui,
                            SUBTITLE,
                            &mut edit.subtitle,
                            &["srt", "ass", "ssa", "vtt"],
                        );
                    });
                    watermark_row(ui, edit, "wm_corner");
                }
            },
        );
    }

    // ── Queue ───────────────────────────────────────────────────────────

    fn queue_panel(&mut self, ui: &mut egui::Ui) {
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
                    job_row(ui, job, &mut cancel, &mut remove, &mut retry);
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
            self.queue.retry(id);
        }
    }

    // ── Windows ─────────────────────────────────────────────────────────

    /// Settings as a GNOME-style dialog: it fades and grows in over a
    /// dimmed window, and fades back out when closed.
    fn settings_window(&mut self, ctx: &egui::Context) {
        let time = if ctx.global_style().animation_time == 0.0 {
            0.0
        } else {
            theme::MOTION
        };
        let shown = ctx.animate_bool_with_time(
            egui::Id::unique("settings_dialog_shown"),
            self.show_settings,
            time,
        );
        if shown == 0.0 {
            return;
        }
        let eased = egui::emath::easing::cubic_out(shown);
        let screen = ctx.content_rect();
        // `size` is the frame's inner size, so account for its margins.
        let size = egui::vec2(
            SETTINGS_WIDTH.min((screen.width() - SETTINGS_SCREEN_MARGIN).max(0.0)),
            SETTINGS_HEIGHT.min((screen.height() - SETTINGS_SCREEN_MARGIN).max(0.0)),
        ) - egui::vec2(32.0, 20.0);
        let size = size.max(egui::Vec2::ZERO);
        let dark = ctx.global_style().visuals.dark_mode;
        let modal = egui::Modal::new(egui::Id::unique("settings_dialog"))
            .area(egui::Modal::default_area(egui::Id::unique("settings_dialog")).fade_in(false))
            .frame(egui::Frame::NONE)
            .backdrop_color(
                egui::Color32::from_black_alpha(if dark { 110 } else { 70 }).gamma_multiply(eased),
            )
            .show(ctx, |ui| {
                let p = theme::palette(ui);
                ui.multiply_opacity(eased);
                // Grows from 94 % around the window's center.
                let center = screen.center().to_vec2();
                let scale = 0.94 + 0.06 * eased;
                let transform = egui::emath::TSTransform::from_translation(center)
                    * egui::emath::TSTransform::from_scaling(scale)
                    * egui::emath::TSTransform::from_translation(-center);
                ui.with_visual_transform(transform, |ui| {
                    egui::Frame::new()
                        .fill(p.panel)
                        .stroke(ui.visuals().window_stroke)
                        .shadow(ui.visuals().window_shadow)
                        .corner_radius(ui.visuals().window_corner_radius)
                        .inner_margin(Margin::symmetric(16, 10))
                        .show(ui, |ui| {
                            ui.set_min_size(size);
                            ui.set_max_size(size);
                            dir::vertical(ui, |ui| {
                                if self.settings_header(ui) {
                                    self.show_settings = false;
                                }
                                ui.add_space(8.0);
                                self.settings_contents(ui, ctx);
                            });
                        });
                });
            });
        if self.show_settings
            && modal.is_top_modal
            && !modal.any_popup_open
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            self.show_settings = false;
        }
    }

    /// The dialog's centered title and round close button, like a libadwaita
    /// header bar. Returns `true` when the close button was clicked.
    fn settings_header(&mut self, ui: &mut egui::Ui) -> bool {
        let p = theme::palette(ui);
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::hover());
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            tr("settings.title"),
            egui::FontId::proportional(15.5),
            p.text,
        );
        let close = egui::Rect::from_center_size(
            egui::pos2(
                dir::mirror_x(rect, rect.max.x - 24.0, 24.0) + 12.0,
                rect.center().y,
            ),
            egui::Vec2::splat(24.0),
        );
        let response = ui
            .interact(close, ui.scope_id().with("close"), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tr("action.close"));
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), tr("action.close"))
        });
        let hover = ui
            .ctx()
            .animate_bool_with_time(response.id, response.hovered(), theme::MOTION);
        ui.painter().circle_filled(
            close.center(),
            12.0,
            p.control.lerp_to_gamma(p.control_hover, hover),
        );
        ui.painter().text(
            close.center(),
            egui::Align2::CENTER_CENTER,
            icons::X,
            egui::FontId::proportional(13.0),
            p.text,
        );
        response.clicked()
    }

    fn settings_contents(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if ui.available_width() < SETTINGS_COMPACT_WIDTH {
            ui.horizontal(|ui| {
                ComboBox::from_id_salt("settings_sections_compact")
                    .selected_text(self.settings_tab.label())
                    .show_ui(ui, |ui| {
                        dir::menu(ui, |ui| {
                            for tab in SettingsTab::ALL {
                                ui.selectable_value(&mut self.settings_tab, tab, tab.label());
                            }
                        });
                    });
                if widgets::icon_button(
                    ui,
                    icons::INFO,
                    tr("welcome.reopen"),
                    Kind::Ghost,
                    Size::Regular,
                )
                .clicked()
                {
                    self.show_settings = false;
                    self.welcome_step = Some(0);
                }
            });
            ui.add_space(8.0);
            self.settings_page_area(ui, ctx);
            return;
        }
        ui.horizontal_top(|ui| {
            // Section list on the start edge, like most apps' preferences.
            dir::vertical(ui, |ui| {
                ui.set_width(SETTINGS_NAV_WIDTH);
                ui.spacing_mut().item_spacing.y = 3.0;
                theme::page_scroll()
                    .id_salt("settings_navigation")
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        widgets::nav_list(ui, "settings_sections", |ui| {
                            let mut chosen = None;
                            for (i, tab) in SettingsTab::ALL.into_iter().enumerate() {
                                let news = tab == SettingsTab::Updates && self.update_news();
                                let selected = self.settings_tab == tab;
                                let item = widgets::nav_item(
                                    ui,
                                    Some(tab.art()),
                                    tab.label(),
                                    selected,
                                    false,
                                    news.then_some(1),
                                );
                                if selected {
                                    chosen = Some((i, item.rect));
                                }
                                if item.clicked() {
                                    self.settings_tab = tab;
                                }
                            }
                            chosen
                        });
                        // Keep help outside the preferences pages and visible while they scroll.
                        ui.add_space((ui.available_height() - 58.0).max(12.0));
                        ui.separator();
                        if ui
                            .add_sized(
                                [SETTINGS_NAV_WIDTH, 44.0],
                                egui::Button::new(icons::label(icons::INFO, tr("welcome.reopen")))
                                    .frame(false)
                                    .wrap(),
                            )
                            .clicked()
                        {
                            self.show_settings = false;
                            self.welcome_step = Some(0);
                        }
                    });
            });
            ui.add_space(12.0);
            let right_width = ui.available_width();
            dir::vertical(ui, |ui| {
                ui.set_width(right_width);
                ui.set_max_width(right_width);
                self.settings_page_area(ui, ctx);
            });
        });
    }

    fn settings_page_area(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // Each section fades and rises in.
        let tab = self.settings_tab as u8;
        widgets::navigation(ui, "settings", 0, tab.into(), tab, |ui, _| {
            theme::page_scroll()
                .id_salt(("settings_page", tab))
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    self.settings_page(ui, ctx);
                    ui.add_space(8.0);
                });
        });
    }

    /// A short, dismissible introduction for first-time users.
    fn welcome_window(&mut self, ctx: &egui::Context) {
        let Some(step) = self.welcome_step else {
            return;
        };
        let modal = welcome_dialog(ctx, step, self.welcome_shell_offer.as_mut());
        match modal.inner {
            WelcomeAction::Back => self.welcome_step = Some(step.saturating_sub(1)),
            WelcomeAction::Next => self.welcome_step = Some(step + 1),
            _ => {}
        }
        if modal.inner == WelcomeAction::Finish || modal.should_close() {
            // Only the last page shows the offer, so skipping the guide
            // earlier leaves the menu off; Settings can still add it.
            if let Some(add) = self.welcome_shell_offer.take() {
                self.settings.shell_menu_setup = true;
                if add && step >= WELCOME_PAGES - 1 && modal.inner == WelcomeAction::Finish {
                    self.shell_menu = true;
                    self.toggle_shell_menu();
                }
            }
            self.welcome_step = None;
            self.settings.welcome_seen = true;
            ctx.data_mut(|data| data.remove::<usize>(Id::unique("welcome_focus")));
        }
    }

    /// The controls of the selected Settings section, as GNOME-style
    /// groups of rows: what a setting is on the start edge, its control on
    /// the end edge.
    fn settings_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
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
    fn toggle_shell_menu(&mut self) {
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
    fn sound_picker(&mut self, ui: &mut egui::Ui) {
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

    fn language_picker(&mut self, ui: &mut egui::Ui) {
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

    /// ffmpeg and yt-dlp, then the optional helper programs, each a row
    /// with whether it was found.
    fn programs_settings(&mut self, ui: &mut egui::Ui) {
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

    // ── Updates ─────────────────────────────────────────────────────────

    fn start_update_check(&mut self, ctx: &egui::Context, manual: bool) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(update::check().map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
        self.settings.last_update_check = now_secs();
        self.update = UpdateState::Checking { manual, rx };
    }

    fn start_update_download(&mut self, release: update::Release, ctx: &egui::Context) {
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

    fn poll_update(&mut self, ctx: &egui::Context) {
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
    fn update_news(&self) -> bool {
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
    fn update_card(&mut self, ui: &mut egui::Ui) {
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
    fn update_card_actions(&self, ui: &mut egui::Ui) -> Option<UpdateAction> {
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
    fn update_settings(&mut self, ui: &mut egui::Ui) {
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

    /// A centered, bounded summary; raw probe output is secondary.
    fn media_info_window(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.media_info else {
            return;
        };
        if dialog.result.is_none() {
            match dialog.rx.try_recv() {
                Ok(result) => dialog.result = Some(result),
                Err(mpsc::TryRecvError::Disconnected) => {
                    dialog.result = Some(Err(tr("info.failed").to_owned()));
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let modal = media_info_dialog(ctx, dialog);
        if modal.should_close() {
            self.media_info = None;
        }
    }
}

/// What the update card asked for.
enum UpdateAction {
    Download(update::Release),
    Retry,
    Skip(String),
    Restart,
}

enum FileAction {
    Remove(usize),
    Swap(usize, usize),
    Info(usize),
    Preview(usize),
    Add,
}

fn start_media_info(ffmpeg: &Path, path: &Path, ctx: &egui::Context) -> MediaInfoDialog {
    let (tx, rx) = mpsc::channel();
    let dialog = MediaInfoDialog {
        name: crate::probe::display_tag(&file_name(path)),
        bytes: std::fs::metadata(path)
            .ok()
            .filter(|m| m.is_file())
            .map(|m| m.len()),
        result: None,
        rx,
    };
    let (ffmpeg, path, ctx) = (ffmpeg.to_path_buf(), path.to_path_buf(), ctx.clone());
    std::thread::spawn(move || {
        let result = ffmpeg::probe(&ffmpeg, &path, None)
            .map(|info| {
                let text = ffmpeg::describe(&ffmpeg, &path, None)
                    .unwrap_or_default()
                    .lines()
                    .filter(|line| {
                        !line.contains("At least one output file") && !line.starts_with("Exiting")
                    })
                    .take(500)
                    .map(crate::probe::display_tag)
                    .collect::<Vec<_>>()
                    .join("\n");
                MediaInfoDetails { info, text }
            })
            .map_err(|e| e.to_string());
        let _ = tx.send(result);
        ctx.request_repaint();
    });
    dialog
}

struct MediaInfoDetails {
    info: crate::probe::MediaInfo,
    text: String,
}

struct MediaInfoDialog {
    name: String,
    bytes: Option<u64>,
    result: Option<Result<MediaInfoDetails, String>>,
    rx: mpsc::Receiver<Result<MediaInfoDetails, String>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WelcomeAction {
    None,
    Back,
    Next,
    Finish,
}

/// A clamped welcome page with a scrollable body and persistent navigation.
/// Uses standard modal/focus behavior and the app's direction-aware controls.
/// How many pages the welcome guide has.
const WELCOME_PAGES: usize = 3;

/// `shell_offer` is the right-click menu switch shown on the last page, if
/// the menu is still to be offered.
fn welcome_dialog(
    ctx: &egui::Context,
    step: usize,
    shell_offer: Option<&mut bool>,
) -> egui::ModalResponse<WelcomeAction> {
    let pages: [_; WELCOME_PAGES] = [
        (
            "welcome.choose_title",
            "welcome.choose_body",
            icons::SLIDERS,
        ),
        ("welcome.start_title", "welcome.start_body", icons::PLAY),
        (
            "welcome.done_title",
            "welcome.done_body",
            icons::FOLDER_OPEN,
        ),
    ];
    let step = step.min(pages.len() - 1);
    let screen = ctx.content_rect();
    let focus_id = Id::unique("welcome_focus");
    let focus_next = ctx.data(|data| data.get_temp::<usize>(focus_id)) != Some(step);
    let modal = dialog_box(ctx, "welcome_guide").show(ctx, |ui| {
        ui.set_width((screen.width() - 64.0).clamp(1.0, 480.0));
        let p = theme::palette(ui);
        let mut action = WelcomeAction::None;
        dir::vertical(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("welcome.title")).strong());
                let width = widgets::button_width(ui, None, tr("welcome.skip"), Size::Regular);
                dir::at_end(ui, width, |ui| {
                    if widgets::button(ui, None, tr("welcome.skip"), Kind::Ghost, Size::Regular)
                        .clicked()
                    {
                        action = WelcomeAction::Finish;
                    }
                });
            });
            ui.add_space(12.0);
            let body_height = (screen.height() - 260.0).clamp(60.0, 270.0);
            ScrollArea::vertical()
                .id_salt(("welcome_body", step))
                .min_scrolled_height(body_height)
                .max_height(body_height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(8.0);
                    ui.vertical_centered(|ui| {
                        // Symbolic artwork is supplementary; the heading names the task.
                        ui.label(RichText::new(pages[step].2).size(48.0).color(p.text_weak));
                        ui.add_space(12.0);
                        ui.add(
                            Label::new(RichText::new(tr(pages[step].0)).size(24.0).strong()).wrap(),
                        );
                    });
                    ui.add_space(16.0);
                    for paragraph in tr(pages[step].1).split("\n\n") {
                        ui.add(Label::new(paragraph).wrap());
                        ui.add_space(8.0);
                    }
                    if step == pages.len() - 1 {
                        ui.add_space(4.0);
                        ui.add(
                            Label::new(
                                RichText::new(tr("welcome.reassurance"))
                                    .small()
                                    .color(p.text_weak),
                            )
                            .wrap(),
                        );
                    }
                });
            ui.add_space(12.0);
            // Outside the scrolling text, so the choice is always in view.
            if step == pages.len() - 1
                && let Some(on) = shell_offer
            {
                line_rows(ui, |ui| {
                    widgets::pref_row(
                        ui,
                        tr("settings.shell_label"),
                        tr("settings.shell_short"),
                        |ui| {
                            widgets::switch(ui, on).on_hover_text(tr("settings.shell_hint"));
                        },
                    );
                });
                ui.add_space(12.0);
            }
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(trf(
                        "welcome.progress",
                        &[("step", &(step + 1).to_string())],
                    ))
                    .color(p.text_weak),
                );
            });
            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                if step > 0 {
                    let arrow = if dir::is_rtl() {
                        icons::ARROW_RIGHT
                    } else {
                        icons::ARROW_LEFT
                    };
                    if widgets::button(
                        ui,
                        Some(arrow),
                        tr("welcome.back"),
                        Kind::Secondary,
                        Size::Regular,
                    )
                    .clicked()
                    {
                        action = WelcomeAction::Back;
                    }
                }
                let label = if step == pages.len() - 1 {
                    "welcome.finish"
                } else {
                    "welcome.next"
                };
                let width = widgets::button_width(ui, None, tr(label), Size::Regular);
                dir::at_end(ui, width, |ui| {
                    let response =
                        widgets::button(ui, None, tr(label), Kind::Primary, Size::Regular);
                    if focus_next {
                        response.request_focus();
                    }
                    if response.clicked() {
                        action = if step == pages.len() - 1 {
                            WelcomeAction::Finish
                        } else {
                            WelcomeAction::Next
                        };
                    }
                });
            });
        });
        action
    });
    ctx.data_mut(|data| data.insert_temp(focus_id, step));
    modal
}

/// A small dialog over the dimmed window; all have the same space inside.
fn dialog_box(ctx: &egui::Context, id: &str) -> egui::Modal {
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(Margin::same(20));
    egui::Modal::new(Id::unique(id)).frame(frame)
}

fn media_info_dialog(ctx: &egui::Context, dialog: &MediaInfoDialog) -> egui::ModalResponse<()> {
    let screen = ctx.content_rect();
    let width = (screen.width() - 64.0).clamp(1.0, 520.0);
    dialog_box(ctx, "media_info_dialog").show(ctx, |ui| {
        ui.set_width(width);
        dir::vertical(ui, |ui| {
            ui.heading(tr("action.media_info"));
            ui.add(Label::new(RichText::new(&dialog.name).strong()).truncate())
                .on_hover_text(&dialog.name);
            ui.add_space(8.0);
            ScrollArea::vertical()
                .id_salt("media_info_body")
                .max_height((screen.height() - 204.0).max(40.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    media_info_contents(ui, dialog);
                });
            ui.add_space(12.0);
            ui.with_layout(dir::trailing(Align::Center), |ui| {
                if widgets::button(ui, None, tr("action.close"), Kind::Secondary, Size::Regular)
                    .clicked()
                {
                    ui.close();
                }
            });
        });
    })
}

fn media_info_contents(ui: &mut egui::Ui, dialog: &MediaInfoDialog) {
    if let Some(bytes) = dialog.bytes {
        row(ui, tr("info.size"), |ui| {
            ui.label(human_size(bytes));
        });
    }
    match &dialog.result {
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("preview.loading"));
            });
        }
        Some(Err(error)) => {
            ui.label(tr("info.failed"));
            widgets::collapsible_section(
                ui,
                "media_info_technical",
                None,
                tr("info.technical"),
                None,
                |ui| {
                    ui.label(error);
                },
            );
        }
        Some(Ok(details)) => {
            let info = &details.info;
            if let Some(format) = &info.format {
                row(ui, tr("info.container"), |ui| {
                    ui.add(Label::new(format).wrap());
                });
            }
            if let Some(bitrate) = info.bitrate_bps {
                row(ui, tr("info.bitrate"), |ui| {
                    ui.label(format!("{:.1} kb/s", bitrate as f64 / 1000.0));
                });
            }
            if let Some(duration) = info.duration_s {
                row(ui, tr("info.duration"), |ui| {
                    ui.label(options::display_time(duration));
                });
            }
            if let (Some(w), Some(h)) = (info.width, info.height) {
                row(ui, tr("info.dimensions"), |ui| {
                    ui.label(format!("{w} × {h}"));
                });
            }
            if let Some(fps) = info.fps {
                row(ui, tr("info.frame_rate"), |ui| {
                    ui.label(format!("{fps:.2}"));
                });
            }
            for (label, present) in [
                ("info.video", info.has_video),
                ("info.audio", info.has_audio),
                ("info.subtitles", info.has_subtitles),
            ] {
                row(ui, tr(label), |ui| {
                    ui.label(tr(if present {
                        "info.present"
                    } else {
                        "info.absent"
                    }));
                });
            }
            for (position, stream) in info.streams.iter().enumerate() {
                ui.add_space(GROUP_GAP);
                ui.push_id(("stream", position), |ui| {
                    let kind = if stream.attached_picture {
                        tr("info.cover")
                    } else {
                        match stream.kind.as_str() {
                            "video" => tr("info.video"),
                            "audio" => tr("info.audio"),
                            "subtitle" => tr("info.subtitles"),
                            "data" => tr("info.data"),
                            "attachment" => tr("info.attachment"),
                            _ => tr("info.other"),
                        }
                    };
                    let title = format!("{} · {}", stream.index, kind);
                    pref_group(ui, Some((&title, "")), |ui| {
                        if let Some(codec) = &stream.codec {
                            row(ui, tr("info.codec"), |ui| {
                                ui.add(Label::new(codec).wrap());
                            });
                        }
                        if let Some(bitrate) = stream.bitrate_bps {
                            row(ui, tr("info.bitrate"), |ui| {
                                ui.label(format!("{:.1} kb/s", bitrate as f64 / 1000.0));
                            });
                        }
                        if let (Some(w), Some(h)) = (stream.width, stream.height) {
                            row(ui, tr("info.dimensions"), |ui| {
                                ui.label(format!("{w} × {h}"));
                            });
                        }
                        if let Some(rate) = stream.sample_rate {
                            row(ui, tr("info.sample_rate"), |ui| {
                                ui.label(format!("{rate} Hz"));
                            });
                        }
                        if let Some(channels) = stream.channels {
                            row(ui, tr("info.channels"), |ui| {
                                ui.label(channels.to_string());
                            });
                        }
                        if let Some(language) = &stream.language {
                            row(ui, tr("info.language"), |ui| {
                                ui.add(Label::new(language).wrap());
                            });
                        }
                    });
                });
            }
            if info.stream_count > info.streams.len() {
                ui.label(tr("info.stream_limit"));
            }
            ui.add_space(8.0);
            widgets::collapsible_section(
                ui,
                "media_info_technical",
                None,
                tr("info.technical"),
                None,
                |ui| {
                    ScrollArea::both()
                        .id_salt("media_info_raw")
                        .max_height(180.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            // Diagnostic output keeps its line structure and a compact font.
                            ui.add(
                                Label::new(
                                    RichText::new(&details.text)
                                        .font(egui::FontId::monospace(11.0)),
                                )
                                .wrap_mode(egui::TextWrapMode::Extend),
                            );
                        });
                },
            );
        }
    }
}

/// What is known about an added file.
struct FileDetails {
    bytes: Option<u64>,
    /// Length in seconds, once probed.
    duration: Option<f64>,
    info: Option<crate::probe::MediaInfo>,
    probed: bool,
    generation: u64,
}

/// What every row of one file list shows.
struct RowContext {
    count: usize,
    /// Order matters, so rows get numbers and move buttons.
    ordered: bool,
    probeable: bool,
    /// Show the preview (eye) button.
    eye: bool,
    /// The row shown in the inline preview.
    selected: Option<usize>,
}

/// Tools whose clip and crop can be set in the preview window.
fn previewable(tool: Tool) -> bool {
    matches!(tool, Tool::ToVideo(_) | Tool::ToDevice(_))
}

/// Tools that show the video inside the editor, and what can be picked on it.
fn inline_preview_mode(tool: Tool) -> Option<PreviewMode> {
    match tool {
        Tool::Trim => Some(PreviewMode::CLIP),
        Tool::Crop | Tool::Delogo => Some(PreviewMode::AREA),
        Tool::Rotate => Some(PreviewMode::ROTATION),
        _ => None,
    }
}

#[path = "tag_editor.rs"]
mod tag_editor;
/// Whether the tool has any settings to show.
#[path = "tool_options.rs"]
mod tool_options;

fn has_options(tool: Tool) -> bool {
    !matches!(
        tool,
        Tool::Mux
            | Tool::MediaInfo
            | Tool::RemoveImageMetadata
            | Tool::RemoveAudio
            | Tool::Normalize
            | Tool::Repair
            | Tool::PdfToText
            | Tool::PdfToHtml
            | Tool::PdfToWord
            | Tool::OfficeToPdf
            | Tool::PdfMerge
            | Tool::PdfSplit
            | Tool::CsoToIso
            | Tool::PdfToExcel
            | Tool::DiscToIso
            | Tool::ExtractSubtitles
            | Tool::ToEbook(_)
    )
}

/// Names for the two inputs of tools that take exactly two files.
fn slot_roles(tool: Tool) -> Option<[&'static str; 2]> {
    match tool {
        Tool::Mux => Some([tr("role.video"), tr("role.audio")]),
        Tool::VideoMix => Some([tr("role.main_video"), tr("role.second_video")]),
        _ => None,
    }
}

/// Where a step of the task editor stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StepState {
    /// Waiting for an earlier step.
    Waiting,
    /// The step to do now.
    Current,
    Done,
}

impl StepState {
    /// The first step: done, or the one to do now.
    fn first(done: bool) -> Self {
        if done { Self::Done } else { Self::Current }
    }

    /// A later step, which waits until it can be done.
    fn later(ready: bool) -> Self {
        if ready { Self::Current } else { Self::Waiting }
    }
}

/// One numbered step of the task editor: a card with a badge, a title and a
/// short explanation above its controls.
fn step(
    ui: &mut egui::Ui,
    number: usize,
    state: StepState,
    title: &str,
    help: &str,
    content: impl FnOnce(&mut egui::Ui),
) {
    card(ui, |ui| {
        step_header(ui, number, state, title, help);
        ui.add_space(12.0);
        content(ui);
    });
}

/// Like [`step`], as a card of exactly `size` for one side of the editor.
fn step_panel(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    number: usize,
    state: StepState,
    title: &str,
    help: &str,
    content: impl FnOnce(&mut egui::Ui),
) {
    let margin = 14;
    // The frame's margin and stroke on both sides.
    let inner = (size - egui::Vec2::splat(f32::from(margin) * 2.0 + 2.0)).max(egui::Vec2::ZERO);
    ui.allocate_ui_with_layout(size, dir::column(), |ui| {
        card_frame(ui)
            .inner_margin(Margin::same(margin))
            .show(ui, |ui| {
                ui.set_min_size(inner);
                ui.set_max_size(inner);
                step_header(ui, number, state, title, help);
                ui.add_space(10.0);
                content(ui);
            });
    });
}

/// Once files are chosen the stacked editor drops the first step's
/// explanation, so the settings below it start higher on the page.
fn stacked_files_help(help: &str, files_chosen: bool) -> &str {
    if files_chosen { "" } else { help }
}

/// A step's badge, title and one-line explanation.
fn step_header(ui: &mut egui::Ui, number: usize, state: StepState, title: &str, help: &str) {
    let p = theme::palette(ui);
    // The text gets exactly the width beside the badge, so a long line wraps
    // instead of pushing the card wider than its column.
    let width = ui.available_width();
    ui.horizontal(|ui| {
        ui.set_max_width(width);
        widgets::step_badge(
            ui,
            number,
            state == StepState::Done,
            state != StepState::Waiting,
        );
        ui.add_space(4.0);
        let text_width = (width - widgets::STEP_BADGE - 4.0 - ui.spacing().item_spacing.x).max(1.0);
        dir::vertical(ui, |ui| {
            ui.set_max_width(text_width);
            ui.spacing_mut().item_spacing.y = 2.0;
            // Wrapped, so a long line in a narrow card never pushes it wider.
            ui.add(Label::new(RichText::new(title).strong().size(16.5)).wrap());
            if !help.is_empty() {
                ui.add(Label::new(RichText::new(help).color(p.text_weak)).wrap());
            }
        });
    });
}

/// Settings → About, like GNOME's About windows: the app's icon, name and
/// version, then links to its page and its licenses.
fn about_page(ui: &mut egui::Ui) {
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

/// A [`widgets::pref_row`] that opens `url` in the browser when clicked,
/// with the "opens outside" arrow on its end edge.
fn link_row(ui: &mut egui::Ui, title: &str, subtitle: &str, url: &str) {
    let p = theme::palette(ui);
    let row = widgets::pref_row(ui, title, subtitle, |ui| {
        ui.label(
            RichText::new(icons::ARROW_SQUARE_OUT)
                .size(16.0)
                .color(p.text_weak),
        );
    });
    let click = ui
        .interact(row.rect, row.id.with("link"), egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(url);
    let hover = ui
        .ctx()
        .animate_bool_with_time(click.id, click.hovered(), theme::MOTION);
    if hover > 0.0 {
        ui.painter().rect_filled(
            row.rect.shrink(1.0),
            CornerRadius::same(theme::RADIUS),
            p.text.gamma_multiply(0.04 * hover),
        );
    }
    if click.clicked() {
        open_url(url);
    }
}

/// A group title in bold. The bundled fonts have no bold weight, so the
/// text is drawn twice, a fraction of a point apart.
fn group_title(ui: &mut egui::Ui, title: &str) {
    const EMBOLDEN: f32 = 0.6;
    let color = theme::palette(ui).text;
    let galley =
        ui.painter()
            .layout_no_wrap(title.to_owned(), egui::FontId::proportional(15.0), color);
    let size = galley.size() + egui::vec2(EMBOLDEN, 0.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, title));
    ui.painter().galley(rect.min, galley.clone(), color);
    ui.painter()
        .galley(rect.min + egui::vec2(EMBOLDEN, 0.0), galley, color);
}

/// A tool's option rows, split by hairlines without a card around them.
fn line_rows(ui: &mut egui::Ui, rows: impl FnOnce(&mut egui::Ui)) {
    dir::vertical(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        rows(ui);
    });
}

/// Space between preferences groups, as on libadwaita's preferences pages.
const GROUP_GAP: f32 = 12.0;

/// A libadwaita preferences group: an optional title and description,
/// then one card of [`widgets::pref_row`]s split by hairlines.
fn pref_group(ui: &mut egui::Ui, heading: Option<(&str, &str)>, rows: impl FnOnce(&mut egui::Ui)) {
    // The title sits close to its card; the page's spacing keeps groups apart.
    dir::vertical(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        if let Some((title, description)) = heading {
            let p = theme::palette(ui);
            // libadwaita's group title: bold, a little inset from the card's edge.
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                group_title(ui, title);
            });
            if !description.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    ui.add(
                        Label::new(RichText::new(description).small().color(p.text_weak)).wrap(),
                    );
                });
            }
            ui.add_space(6.0);
        }
        card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            rows(ui);
        });
    });
}

/// A small circled position number for ordered lists.
fn position_badge(ui: &mut egui::Ui, number: usize) {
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
fn empty_slot(ui: &mut egui::Ui, number: usize, role: &str) -> bool {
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

/// Reserve the clear action before laying out the editor, including on the
/// frame that receives the first character. TextEdit's width includes its frame.
fn tool_search(ui: &mut egui::Ui, text: &mut String) -> (egui::Response, bool) {
    let p = theme::palette(ui);
    // The field takes the sidebar's full width; its clear button sits inside
    // it at the end edge, and only while there is something to clear.
    const CLEAR: f32 = 22.0;
    let clear_room = (CLEAR + 10.0) as i8;
    let margin = if dir::is_rtl() {
        Margin {
            left: clear_room,
            right: 10,
            top: 7,
            bottom: 7,
        }
    } else {
        Margin {
            left: 10,
            right: clear_room,
            top: 7,
            bottom: 7,
        }
    };
    let width = ui.available_width().max(0.0);
    let search = ui.add_sized(
        egui::vec2(width, theme::BUTTON_HEIGHT),
        TextEdit::singleline(text)
            .id(Id::unique("tool_search"))
            .hint_text(icons::label(icons::MAGNIFYING_GLASS, tr("grid.search")))
            .align(egui::Align2([dir::start(), Align::Center]))
            .background_color(p.surface)
            .margin(margin)
            .desired_width(0.0),
    );
    let mut clear = false;
    if !text.is_empty() {
        let field = search.rect;
        let x = dir::mirror_x(field, field.right() - 5.0 - CLEAR, CLEAR);
        let button = egui::Rect::from_min_size(
            egui::pos2(x, field.center().y - CLEAR / 2.0),
            egui::Vec2::splat(CLEAR),
        );
        clear = widgets::field_clear_button(ui, button, tr("action.clear")).clicked();
    }
    (search, clear)
}

/// Lays out `content` at most `max_width` wide, centered in the available space.
fn centered(ui: &mut egui::Ui, max_width: f32, content: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width().min(max_width);
    let pad = ((ui.available_width() - width) / 2.0).max(0.0);
    ui.horizontal_top(|ui| {
        ui.add_space(pad);
        dir::vertical(ui, |ui| {
            ui.set_width(width);
            content(ui);
        });
    });
}

/// "Supported: MP4, MKV, …" for the drop zone.
fn formats_line(kind: InputKind) -> String {
    let exts = kind.extensions();
    if exts.is_empty() {
        return String::new();
    }
    let mut list = exts
        .iter()
        .take(SHOWN_EXTENSIONS)
        .map(|e| e.to_ascii_uppercase())
        .collect::<Vec<_>>()
        .join(", ");
    if exts.len() > SHOWN_EXTENSIONS {
        list.push_str(", …");
    }
    trf("drop.formats", &[("list", &list)])
}

/// A colored icon for a file, chosen by its type.
fn file_art(path: &Path, kind: InputKind) -> art::Art {
    use art::{glyph, hue};
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let ext = ext.as_str();
    let (glyph, hue) = match (kind, ext) {
        (InputKind::Folder, _) => (glyph::HARD_DRIVE, hue::SLATE),
        (InputKind::Disc, _) | (_, "iso" | "cso") => (glyph::DISC, hue::VIOLET),
        _ if catalog::AUDIO_EXTENSIONS.contains(&ext) => (glyph::FILE_AUDIO, hue::PINK),
        (InputKind::Slides, _)
            if catalog::InputKind::Images.extensions().contains(&ext) && ext != "gif" =>
        {
            (glyph::FILE_IMAGE, hue::GREEN)
        }
        (InputKind::Media | InputKind::Slides, _) => (glyph::FILE_VIDEO, hue::BLUE),
        (InputKind::Images, _) => (glyph::FILE_IMAGE, hue::GREEN),
        (_, "pdf") => (glyph::FILE_PDF, hue::RED),
        (_, "docx" | "doc" | "odt" | "rtf") => (glyph::FILE_DOC, hue::INDIGO),
        (_, "xlsx" | "xlsm" | "xls" | "ods" | "csv" | "tsv") => (glyph::EXCEL, hue::EMERALD),
        (_, "pptx" | "ppt" | "odp") => (glyph::FILE_DOC, hue::ORANGE),
        (_, "html" | "htm") => (glyph::FILE_HTML, hue::ORANGE),
        (_, "txt" | "md") => (glyph::FILE_TXT, hue::SLATE),
        (InputKind::Ebooks, _) => (glyph::BOOK, hue::AMBER),
        _ => (glyph::FILE_TEXT, hue::SLATE),
    };
    art::Art { glyph, hue }
}

/// Whether a path is a valid input for this kind of tool.
fn accepts_input(kind: InputKind, path: &Path) -> bool {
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
fn scan_input_folder(root: PathBuf, kind: InputKind, limit: usize) -> Vec<PathBuf> {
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

/// A file size such as `12.4 MB` (decimal units, like file managers).
fn human_size(bytes: u64) -> String {
    download::human_bytes(bytes as f64)
}

/// Shows release notes written in simple Markdown: headings, bullet lists
/// and paragraphs, with emphasis, code marks and link targets left out.
fn release_notes(ui: &mut egui::Ui, notes: &str) {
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
fn plain_markdown(text: &str) -> String {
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

/// The app's icon and name, at the top of the sidebar or header bar.
fn app_title(ui: &mut egui::Ui) {
    widgets::icon_tile(ui, art::LOGO, 26.0, true);
    ui.label(RichText::new(tr("app.name")).size(16.0).strong());
}

/// A libadwaita card: white (lit in dark mode), rounded, softly shadowed.
fn card_frame(ui: &egui::Ui) -> egui::Frame {
    let p = theme::palette(ui);
    let dark = ui.visuals().dark_mode;
    egui::Frame::new()
        .fill(p.surface)
        .stroke(widgets::card_stroke(&p, dark))
        .shadow(widgets::card_shadow(dark))
        .corner_radius(CornerRadius::same(theme::CARD_RADIUS))
}

/// A rounded surface that groups related controls.
fn card(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    card_frame(ui)
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui);
        });
}

/// Each category retains its position. Search and Favorites keep the same
/// position even when an opened tool belongs to a different category.
fn browse_scroll_id(category: Category, favorites: bool, searching: bool) -> Id {
    Id::unique((
        "tool_cards",
        (!searching && !favorites).then_some(category),
        !searching && favorites,
        searching,
    ))
}

/// Matches every query word anywhere in the tool's searchable details.
fn tool_matches_search(tool: Tool, terms: &[String]) -> bool {
    let searchable = format!(
        "{} {} {} {} {}",
        tool.label(),
        tool.description(),
        tool.category().label(),
        tool.group_label(),
        card_detail(tool)
    )
    .to_lowercase();
    terms.iter().all(|term| searchable.contains(term))
}

/// The second line on a tool card: the file extension or a device's screen box.
/// Empty when it would only repeat the name, as ".mp4" under "MP4" or
/// "MP4 (H.265)" does; ".jxl" under "JPEG XL" stays.
fn card_detail(tool: Tool) -> String {
    let ext = match tool {
        Tool::ToVideo(f) => f.ext(),
        Tool::ToAudio(f) => f.ext(),
        Tool::ToImage(f) => f.ext(),
        _ => "",
    };
    if !ext.is_empty() {
        let first_word = tool.label().split_whitespace().next().unwrap_or_default();
        return if first_word.eq_ignore_ascii_case(ext) {
            String::new()
        } else {
            format!(".{ext}")
        };
    }
    match tool {
        Tool::ToDevice(d) => {
            let p = d.profile();
            format!("{}×{} · H.264", p.max_width, p.max_height)
        }
        _ => String::new(),
    }
}

/// The first sentence of a tool's description, for the editor header. The
/// full text is shown on hover. Text without a sentence break is kept whole.
fn first_sentence(text: &str) -> &str {
    let end = [". ", "。", "! ", "? "]
        .iter()
        .filter_map(|mark| text.find(mark).map(|i| i + mark.trim_end().len()))
        .min();
    match end {
        Some(end) if end < text.len() => text[..end].trim_end(),
        _ => text,
    }
}

/// What a preset does, for its card: the tool, and the size limit for images.
fn preset_summary(preset: &settings::Preset) -> String {
    let tool = preset.tool.label();
    match (preset.tool.input_kind(), preset.options.image_max_side) {
        (InputKind::Images | InputKind::Photos, Some(side)) => {
            format!("{tool} · {}", trf("preset.max_side", &[("px", &side)]))
        }
        _ => tool.to_owned(),
    }
}

/// Where a card's ⋮ button goes: at its end edge, on top of the card.
fn card_actions(ui: &mut egui::Ui, card: egui::Rect, id: &str) -> egui::Ui {
    const SIDE: f32 = 28.0;
    let x = dir::mirror_x(card, card.right() - 10.0 - SIDE, SIDE);
    let rect = egui::Rect::from_min_size(egui::pos2(x, card.top() + 10.0), egui::Vec2::splat(SIDE));
    ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id)
            .max_rect(rect)
            .layout(dir::leading(Align::Center)),
    )
}

/// A card's ⋮ menu, opening under the button and lined up with its end edge
/// so it stays over its own card.
fn card_menu(button: &egui::Response) -> egui::Popup<'_> {
    let align = if dir::is_rtl() {
        egui::RectAlign::BOTTOM_START
    } else {
        egui::RectAlign::BOTTOM_END
    };
    egui::Popup::menu(button).align(align)
}

/// Whether a preset of `tool` runs on `path` as it is: a file of a kind the tool
/// takes. Tools that take folders, drives or nothing open their editor instead.
fn preset_takes(tool: Tool, path: &Path) -> bool {
    let exts = tool.input_kind().extensions();
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| exts.contains(&e.to_ascii_lowercase().as_str()))
}

/// Gives a loaded job an output name that doesn't overwrite anything.
fn fresh_output(spec: &JobSpec, allocator: &mut OutputAllocator<'_>) -> PathBuf {
    if spec.tool == Tool::Download {
        return spec.output.clone();
    }
    let dir = spec.output.parent().unwrap_or(Path::new("."));
    let stem = spec
        .output
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = spec
        .output
        .extension()
        .map(|e| e.to_string_lossy().into_owned());
    allocator.allocate(dir, &stem, "", ext.as_deref(), Path::exists)
}

/// A drive as the picker lists it: "HL-DT-ST DVDRAM GH24 (/dev/sr0)".
fn drive_label(drive: &disc::Drive) -> String {
    if drive.name.is_empty() {
        drive.path.clone()
    } else {
        format!("{} ({})", drive.name, drive.path)
    }
}

fn job_source(spec: &JobSpec) -> String {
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

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Formats a duration as `m:ss` or `h:mm:ss`.
fn clock(d: Duration) -> String {
    options::clock_seconds(d.as_secs())
}

/// Estimated time left from elapsed time and progress.
fn time_left(elapsed: Duration, progress: f32) -> Option<Duration> {
    (MIN_PROGRESS_FOR_ETA..1.0)
        .contains(&progress)
        .then(|| elapsed.mul_f32((1.0 - progress) / progress))
}

/// One labelled row of a two-column options grid.
/// One option of a tool: a GNOME boxed-list row with its controls at the
/// end. Rows go inside a [`pref_group`].
fn row(ui: &mut egui::Ui, label: &str, content: impl FnOnce(&mut egui::Ui)) {
    widgets::pref_row(ui, label, "", content);
}

/// The screen recorder's options.
/// The moments Extract Frames saves, in one row: a removable chip for each,
/// then a field to type more (Enter adds them).
fn frame_times_rows(
    ui: &mut egui::Ui,
    times: &mut Vec<f64>,
    text: &mut String,
    error: &mut Option<String>,
) {
    let p = theme::palette(ui);
    widgets::pref_block(ui, tr("frames.moments"), |ui| {
        dir::vertical(ui, |ui| {
            let mut remove = None;
            ui.horizontal_wrapped(|ui| {
                for (i, t) in times.iter().enumerate() {
                    if widgets::button(
                        ui,
                        Some(icons::X),
                        &options::display_time(*t),
                        Kind::Secondary,
                        Size::Small,
                    )
                    .on_hover_text(tr("frames.remove"))
                    .clicked()
                    {
                        remove = Some(i);
                    }
                }
                let field = ui.add(
                    TextEdit::singleline(text)
                        .hint_text(tr("frames.type_hint"))
                        .desired_width(150.0),
                );
                if field.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    && !text.trim().is_empty()
                {
                    match options::parse_frame_times(text) {
                        Ok(typed) => {
                            for t in typed {
                                options::add_frame_time(times, t);
                            }
                            text.clear();
                            *error = None;
                        }
                        Err(bad) => *error = Some(bad),
                    }
                }
                if times.len() > 1
                    && widgets::button(ui, None, tr("frames.clear"), Kind::Ghost, Size::Small)
                        .clicked()
                {
                    times.clear();
                }
            });
            if let Some(i) = remove {
                times.remove(i);
            }
            match error {
                Some(bad) => {
                    ui.colored_label(p.danger, trf("frames.bad_time", &[("time", bad)]));
                }
                None if times.is_empty() => {
                    ui.label(RichText::new(tr("preview.marks_hint")).color(p.text_weak));
                }
                None => {}
            }
        });
    });
}

/// What part of the screen to capture; `devices` is `None` while still being
/// found. With `system_dialog`, a custom area is drawn in the system's own
/// dialog (Wayland) instead of typed in.
fn area_rows(
    ui: &mut egui::Ui,
    id: &str,
    area: &mut options::RecordArea,
    region: &mut options::ScreenRect,
    devices: Option<&capture::Devices>,
    system_dialog: bool,
) {
    use options::RecordArea;
    let monitors = devices.map_or(&[][..], |d| &d.monitors);
    let mut areas = vec![RecordArea::Screen];
    areas.extend((0..monitors.len() as u32).map(RecordArea::Monitor));
    areas.push(RecordArea::Region);
    if (devices.is_some() || system_dialog) && !areas.contains(area) {
        *area = RecordArea::Screen;
    }
    row(ui, tr("record.area"), |ui| {
        combo(ui, id, area, &areas, |a| match a {
            RecordArea::Screen => tr("record.area_screen").to_owned(),
            RecordArea::Monitor(i) => monitors.get(i as usize).map_or_else(
                || format!("{} {}", tr("record.screen"), i + 1),
                |m| match m.rect {
                    Some(r) => format!("{} ({}×{})", m.name, r.width, r.height),
                    None => m.name.clone(),
                },
            ),
            RecordArea::Region if system_dialog => tr("shot.area_pick").to_owned(),
            RecordArea::Region => tr("record.area_region").to_owned(),
        });
    });
    if *area == RecordArea::Region && !system_dialog {
        let side = options::MIN_RECORD_SIDE..=options::MAX_RECORD_SIDE;
        row(ui, tr("record.position"), |ui| {
            ui.add(
                DragValue::new(&mut region.x)
                    .range(0..=options::MAX_RECORD_SIDE)
                    .prefix("x "),
            );
            ui.add(
                DragValue::new(&mut region.y)
                    .range(0..=options::MAX_RECORD_SIDE)
                    .prefix("y "),
            );
        });
        row(ui, tr("record.size"), |ui| {
            ui.add(
                DragValue::new(&mut region.width)
                    .range(side.clone())
                    .suffix(" px"),
            );
            ui.label("×");
            ui.add(DragValue::new(&mut region.height).range(side).suffix(" px"));
        });
    }
}

/// The screenshot tool's options.
fn screenshot_rows(
    ui: &mut egui::Ui,
    s: &mut options::ScreenshotOptions,
    devices: Option<&capture::Devices>,
) {
    let wayland = capture::system_picks_area();
    area_rows(
        ui,
        "shot_area",
        &mut s.area,
        &mut s.region,
        devices,
        wayland,
    );
    row(ui, tr("option.output_format"), |ui| {
        let choices = options::ShotFormat::ALL.map(|f| (f, f.label()));
        widgets::segmented(ui, &mut s.format, &choices);
    });
    row(ui, tr("shot.delay"), |ui| {
        ui.add(
            DragValue::new(&mut s.delay_s)
                .range(0..=options::MAX_SHOT_DELAY_S)
                .suffix(tr("shot.seconds_suffix")),
        );
    });
    // The portal draws the pointer as the system decides.
    if !wayland {
        switch_row(ui, tr("record.cursor"), &mut s.cursor);
    }
    switch_row(ui, tr("shot.minimize"), &mut s.minimize);
}

/// Shows recorder options; `audio_only` hides screen and video controls.
/// `devices` is `None` while detection is still in progress. The selected audio
/// source may be adjusted to an available choice once devices are known.
fn record_rows(
    ui: &mut egui::Ui,
    r: &mut options::RecordOptions,
    devices: Option<&capture::Devices>,
    audio_only: bool,
) {
    use options::{RecordAudio, RecordQuality};
    if !audio_only && !capture::system_picks_area() {
        area_rows(
            ui,
            "record_area",
            &mut r.area,
            &mut r.region,
            devices,
            false,
        );
    }
    let audio_choices = match devices {
        Some(d) => {
            let mut choices = d.audio_choices();
            if audio_only {
                choices.retain(|a| *a != RecordAudio::None);
            }
            if !choices.contains(&r.audio) {
                r.audio = *choices
                    .get(if audio_only { 0 } else { 1 })
                    .unwrap_or(&RecordAudio::None);
            }
            choices
        }
        None => vec![r.audio],
    };
    // Windows and macOS need a loopback device to record what they play.
    let loopback_hint = match devices {
        Some(d) if d.loopback.is_none() && cfg!(windows) => tr("record.loopback_windows"),
        Some(d) if d.loopback.is_none() && cfg!(target_os = "macos") => tr("record.loopback_mac"),
        _ => "",
    };
    let audio_row = |ui: &mut egui::Ui| {
        combo(ui, "record_audio", &mut r.audio, &audio_choices, |a| {
            a.label().to_owned()
        });
    };
    if loopback_hint.is_empty() {
        row(ui, tr("option.audio"), audio_row);
    } else {
        row_hint(ui, tr("option.audio"), loopback_hint, audio_row);
    }
    if audio_only {
        if audio_choices.is_empty() {
            ui.label(tr("record.no_audio"));
        }
        switch_row(ui, tr("record.countdown"), &mut r.countdown);
        return;
    }
    row_hint(ui, tr("option.output_format"), r.format.hint(), |ui| {
        let choices = options::RecordFormat::ALL.map(|f| (f, f.label()));
        widgets::segmented(ui, &mut r.format, &choices);
    });
    row(ui, tr("option.quality"), |ui| {
        let choices = RecordQuality::ALL.map(|q| (q, q.label()));
        widgets::segmented(ui, &mut r.quality, &choices);
    });
    resolution_row(ui, &mut r.resolution);
    row(ui, tr("option.fps"), |ui| {
        ui.add(DragValue::new(&mut r.fps).range(1..=options::MAX_RECORD_FPS));
    });
    switch_row(ui, tr("record.cursor"), &mut r.cursor);
    switch_row(ui, tr("record.countdown"), &mut r.countdown);
    switch_row(ui, tr("record.minimize"), &mut r.minimize);
}

/// The video downloader's options. `best` is the link's tallest picture, if known.
fn download_rows(ui: &mut egui::Ui, d: &mut options::DownloadOptions, best: Option<u32>) {
    row(ui, tr("option.download_kind"), |ui| {
        combo(ui, "download_kind", &mut d.kind, &DownloadKind::ALL, |k| {
            k.label().to_owned()
        });
    });
    if d.kind == DownloadKind::Video {
        let hint = best.map_or_else(
            || tr("download.quality_hint").to_owned(),
            |h| trf("download.quality_hint_best", &[("height", &h)]),
        );
        row_hint(ui, tr("option.quality"), &hint, |ui| {
            // Only heights the link offers, once it is known.
            if let (Some(h), Some(best)) = (d.max_height, best)
                && h > best
            {
                d.max_height = None;
            }
            let mut choices: Vec<Option<u32>> = vec![None];
            choices.extend(
                options::DOWNLOAD_HEIGHTS
                    .into_iter()
                    .filter(|&h| best.is_none_or(|best| h <= best))
                    .map(Some),
            );
            combo(
                ui,
                "download_height",
                &mut d.max_height,
                &choices,
                |h| match h {
                    None => tr("download.best").to_owned(),
                    Some(h) => height_label(h),
                },
            );
        });
        let format_hint = match d.container {
            options::DownloadContainer::Mp4 => tr("download.container_mp4_hint"),
            options::DownloadContainer::Mkv => tr("download.container_mkv_hint"),
            options::DownloadContainer::Webm => tr("download.container_webm_hint"),
        };
        row_hint(ui, tr("option.output_format"), format_hint, |ui| {
            let choices = options::DownloadContainer::ALL.map(|c| (c, c.label()));
            widgets::segmented(ui, &mut d.container, &choices);
        });
    } else if d.kind == DownloadKind::Audio {
        row(ui, tr("option.output_format"), |ui| {
            combo(
                ui,
                "download_audio",
                &mut d.audio_format,
                &options::DownloadAudio::ALL,
                |a| a.label().to_owned(),
            );
        });
    }
    row_hint(
        ui,
        tr("download.playlist"),
        tr("download.playlist_hint"),
        |ui| {
            widgets::switch(ui, &mut d.playlist);
        },
    );
    if d.kind == DownloadKind::Video || d.kind == DownloadKind::Subtitles {
        row(
            ui,
            tr(if d.kind == DownloadKind::Subtitles {
                "download.subtitles_label"
            } else {
                "download.subtitles"
            }),
            |ui| {
                if d.kind == DownloadKind::Video {
                    widgets::switch(ui, &mut d.subtitles);
                }
                if d.subtitles || d.save_subtitles || d.kind == DownloadKind::Subtitles {
                    ui.add(
                        TextEdit::singleline(&mut d.subtitle_langs)
                            .hint_text("en")
                            .char_limit(options::MAX_SUBTITLE_LANGS_LEN)
                            .desired_width(90.0),
                    )
                    .on_hover_text(tr("download.subtitle_langs_hint"));
                }
            },
        );
    }
    let media = matches!(d.kind, DownloadKind::Video | DownloadKind::Audio);
    if media {
        let cover = download::supports_cover(d);
        row(ui, tr("download.cover"), |ui| {
            ui.add_enabled_ui(cover, |ui| widgets::switch(ui, &mut d.embed_thumbnail))
                .response
                .on_disabled_hover_text(tr("download.cover_unsupported"));
        });
        switch_row(ui, tr("download.metadata"), &mut d.embed_metadata);
    }
    row_hint(
        ui,
        tr("download.speed_label"),
        tr("download.speed_hint"),
        |ui| {
            optional_number(
                ui,
                &mut d.rate_limit_kbps,
                2000,
                50..=options::MAX_RATE_LIMIT_KBPS,
                " KB/s",
                tr("download.unlimited"),
            );
        },
    );
    widgets::collapsible_section(
        ui,
        "download_advanced",
        None,
        tr("download.advanced"),
        None,
        |ui| {
            if d.playlist {
                row_hint(
                    ui,
                    tr("download.playlist_items"),
                    tr("download.playlist_items_hint"),
                    |ui| {
                        ui.add(
                            TextEdit::singleline(&mut d.playlist_items)
                                .hint_text("1:5,8,10")
                                .char_limit(256)
                                .desired_width(150.0),
                        );
                    },
                );
            }
            if media {
                switch_row(ui, tr("download.clip"), &mut d.clip);
                if d.clip {
                    row(ui, tr("download.clip_start"), |ui| {
                        ui.add(
                            DragValue::new(&mut d.start_seconds)
                                .range(0..=604800)
                                .suffix(" s"),
                        );
                    });
                    row(ui, tr("download.clip_end"), |ui| {
                        optional_number(
                            ui,
                            &mut d.end_seconds,
                            d.start_seconds.saturating_add(60),
                            1..=604800,
                            " s",
                            tr("download.to_end"),
                        );
                    });
                }
                switch_row(ui, tr("download.split_chapters"), &mut d.split_chapters);
                row_hint(
                    ui,
                    tr("download.remove_sponsors"),
                    tr("download.sponsor_hint"),
                    |ui| {
                        widgets::switch(ui, &mut d.remove_sponsors);
                    },
                );
                row_hint(
                    ui,
                    tr("download.remember"),
                    tr("download.remember_hint"),
                    |ui| {
                        widgets::switch(ui, &mut d.remember_downloads);
                    },
                );
                row_hint(
                    ui,
                    tr("download.live_start"),
                    tr("download.live_hint"),
                    |ui| {
                        widgets::switch(ui, &mut d.live_from_start);
                    },
                );
            }
            if media || d.kind == DownloadKind::Subtitles {
                if media {
                    switch_row(ui, tr("download.save_subtitles"), &mut d.save_subtitles);
                }
                if d.save_subtitles && d.kind == DownloadKind::Audio {
                    row(ui, tr("download.subtitles_label"), |ui| {
                        ui.add(
                            TextEdit::singleline(&mut d.subtitle_langs)
                                .char_limit(options::MAX_SUBTITLE_LANGS_LEN)
                                .desired_width(100.0),
                        );
                    });
                }
                ui.add_enabled_ui(
                    (d.kind == DownloadKind::Video && d.subtitles)
                        || d.save_subtitles
                        || d.kind == DownloadKind::Subtitles,
                    |ui| {
                        switch_row(ui, tr("download.auto_subtitles"), &mut d.auto_subtitles);
                    },
                );
            }
            if media {
                switch_row(ui, tr("download.save_thumbnail"), &mut d.save_thumbnail);
                switch_row(ui, tr("download.save_info"), &mut d.save_info_json);
                switch_row(ui, tr("download.save_description"), &mut d.save_description);
            }
            row_hint(
                ui,
                tr("download.fragments"),
                tr("download.fragments_hint"),
                |ui| {
                    ui.add(DragValue::new(&mut d.concurrent_fragments).range(1..=16));
                },
            );
            row(ui, tr("download.retries"), |ui| {
                ui.add(DragValue::new(&mut d.retries).range(0..=100));
            });
            row_hint(
                ui,
                tr("download.cookies"),
                tr("download.cookies_hint"),
                |ui| {
                    ui.add(
                        TextEdit::singleline(&mut d.cookies_file)
                            .char_limit(4096)
                            .desired_width(140.0),
                    );
                    let browse = widgets::button(
                        ui,
                        Some(icons::FOLDER_OPEN),
                        tr("action.browse"),
                        Kind::Secondary,
                        Size::Small,
                    )
                    .clicked();
                    if let Some(path) = choose_file(ui, "cookies", browse, &[]) {
                        d.cookies_file = path.to_string_lossy().into_owned();
                    }
                },
            );
        },
    );
}

/// `1080p (Full HD)` and the like.
fn height_label(height: u32) -> String {
    let name = match height {
        4320 => " (8K)",
        2160 => " (4K)",
        1440 => " (2K)",
        1080 => " (Full HD)",
        720 => " (HD)",
        _ => "",
    };
    format!("{height}p{name}")
}

/// A grid row with a short explanation under the control.
/// An on/off option: a [`row`] ending in a switch, as in GNOME.
fn switch_row(ui: &mut egui::Ui, label: &str, on: &mut bool) {
    row(ui, label, |ui| {
        widgets::switch(ui, on);
    });
}

/// A [`row`] with a line of explanation under its title.
fn row_hint(ui: &mut egui::Ui, label: &str, hint: &str, content: impl FnOnce(&mut egui::Ui)) {
    widgets::pref_row(ui, label, hint, content);
}

/// Trim's options as a GNOME boxed list; its in and out points are set
/// under the video.
fn trim_settings(ui: &mut egui::Ui, opts: &mut Options) {
    line_rows(ui, |ui| {
        widgets::pref_row(ui, tr("option.stream_copy"), tr("hint.stream_copy"), |ui| {
            widgets::switch(ui, &mut opts.stream_copy);
        });
        // Re-encoding settings matter only without a fast cut.
        if !opts.stream_copy {
            widgets::pref_row(ui, tr("option.quality"), tr("hint.quality"), |ui| {
                let choices = Quality::ALL.map(|v| (v, v.label()));
                widgets::segmented(ui, &mut opts.quality, &choices);
            });
            widgets::pref_row(ui, tr("option.resolution"), tr("hint.resolution"), |ui| {
                combo(
                    ui,
                    "resolution",
                    &mut opts.resolution,
                    &Resolution::ALL,
                    |v| v.label(),
                );
            });
        }
    });
}

fn quality_row(ui: &mut egui::Ui, q: &mut Quality) {
    row_hint(ui, tr("option.quality"), tr("hint.quality"), |ui| {
        let choices = Quality::ALL.map(|v| (v, v.label()));
        widgets::segmented(ui, q, &choices);
    });
}

fn resolution_row(ui: &mut egui::Ui, r: &mut Resolution) {
    row_hint(ui, tr("option.resolution"), tr("hint.resolution"), |ui| {
        combo(ui, "resolution", r, &Resolution::ALL, |v| v.label())
    });
}

fn volume_row(ui: &mut egui::Ui, db: &mut f32) {
    row(ui, tr("option.volume"), |ui| {
        theme::slider(
            ui,
            Slider::new(db, -options::MAX_VOLUME_DB..=options::MAX_VOLUME_DB)
                .suffix(" dB")
                .step_by(0.5),
        );
    });
}

fn time_input(
    ui: &mut egui::Ui,
    text: &mut String,
    desired_width: f32,
    hint_text: &str,
    other_time: Option<(&str, bool)>,
) {
    let p = theme::palette(ui);
    let trimmed = text.trim().to_owned();
    let is_malformed = !trimmed.is_empty()
        && (trimmed.len() > 32
            || trimmed.chars().any(|c| c.is_control())
            || options::parse_timestamp(&trimmed).is_err());

    let is_empty_window = if !is_malformed && !trimmed.is_empty() {
        if let Some((other_str, is_other_start)) = other_time {
            let other_trimmed = other_str.trim();
            if !other_trimmed.is_empty() {
                if let (Ok(Some(my_val)), Ok(Some(other_val))) = (
                    options::parse_timestamp(&trimmed),
                    options::parse_timestamp(other_trimmed),
                ) {
                    if is_other_start {
                        my_val <= other_val
                    } else {
                        my_val >= other_val
                    }
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        }
    } else {
        false
    };

    let mut widget = TextEdit::singleline(text).desired_width(desired_width);
    if !hint_text.is_empty() {
        widget = widget.hint_text(hint_text);
    }
    let response = ui.add(widget);
    if is_malformed {
        ui.painter().rect_stroke(
            response.rect,
            CornerRadius::same(theme::RADIUS),
            Stroke::new(1.5, p.danger),
            StrokeKind::Inside,
        );
        let _ = response.on_hover_text(trf("error.bad_timestamp", &[("value", &trimmed)]));
    } else if is_empty_window {
        ui.painter().rect_stroke(
            response.rect,
            CornerRadius::same(theme::RADIUS),
            Stroke::new(1.5, p.danger),
            StrokeKind::Inside,
        );
        let _ = response.on_hover_text(tr("error.empty_trim"));
    }
}

fn trim_rows(ui: &mut egui::Ui, edit: &mut Edit) {
    row(ui, tr("option.start"), |ui| {
        let end_clone = edit.trim_end.clone();
        time_input(
            ui,
            &mut edit.trim_start,
            140.0,
            tr("hint.timestamp"),
            Some((&end_clone, false)),
        );
    });
    row(ui, tr("option.end"), |ui| {
        let start_clone = edit.trim_start.clone();
        time_input(
            ui,
            &mut edit.trim_end,
            140.0,
            tr("hint.timestamp"),
            Some((&start_clone, true)),
        );
    });
}

/// What a format preset does, in one line: its quality and width limit.
/// Whether a preset's quality changes the output: the format is lossy and the
/// encoder that will write it reads the setting (WebP needs ffmpeg's libwebp;
/// the native fallback is lossless).
fn quality_applies(format: ImageFormat, has_ffmpeg: bool) -> bool {
    format.has_quality() && (format != ImageFormat::Webp || has_ffmpeg)
}

fn image_preset_summary(preset: options::ImageFormatPreset, show_quality: bool) -> String {
    let width = preset.max_width.map_or_else(
        || tr("image_preset.original_width").to_owned(),
        |px| trf("image_preset.width_px", &[("px", &px)]),
    );
    if show_quality {
        trf(
            "image_preset.summary",
            &[("quality", &preset.quality), ("width", &width)],
        )
    } else {
        width
    }
}

/// Image size, rotation and grayscale rows; `show_size` is off when a format
/// preset sets the size instead.
fn image_rows(ui: &mut egui::Ui, opts: &mut options::Options, show_size: bool) {
    if show_size {
        row(ui, tr("option.max_side"), |ui| {
            optional_number(
                ui,
                &mut opts.image_max_side,
                1920,
                options::MIN_IMAGE_SIDE..=options::MAX_IMAGE_SIDE,
                " px",
                tr("option.original"),
            );
        });
    }
    row(ui, tr("option.rotation"), |ui| {
        let mut choices: Vec<Option<Rotation>> = vec![None];
        choices.extend(Rotation::ALL.map(Some));
        combo(
            ui,
            "image_rotation",
            &mut opts.image_rotation,
            &choices,
            |r| {
                r.map_or_else(
                    || tr("option.none_short").to_owned(),
                    |r| r.label().to_owned(),
                )
            },
        );
    });
    switch_row(ui, tr("option.grayscale"), &mut opts.grayscale);
}

/// The audio options' rows, for the card they sit in.
fn audio_rows(ui: &mut egui::Ui, audio: &mut options::AudioSettings, lossy: bool) {
    {
        if lossy {
            row(ui, tr("option.audio_bitrate"), |ui| {
                optional_number(
                    ui,
                    &mut audio.bitrate_kbps,
                    192,
                    8..=options::MAX_AUDIO_KBPS,
                    " kb/s",
                    tr("option.auto_quality"),
                );
            });
        }
        row(ui, tr("option.sample_rate"), |ui| {
            let mut choices: Vec<Option<u32>> = vec![None];
            choices.extend(options::SAMPLE_RATES.map(Some));
            combo(ui, "sample_rate", &mut audio.sample_rate, &choices, |r| {
                r.map_or_else(|| tr("option.original").to_owned(), |hz| format!("{hz} Hz"))
            });
        });
        row(ui, tr("option.channels"), |ui| {
            combo(ui, "channels", &mut audio.channels, &Channels::ALL, |c| {
                c.label().to_owned()
            });
        });
        volume_row(ui, &mut audio.volume_db);
    }
}

/// A checkbox that enables a numeric field; unchecked means `None`.
fn optional_number(
    ui: &mut egui::Ui,
    value: &mut Option<u32>,
    default: u32,
    range: std::ops::RangeInclusive<u32>,
    suffix: &str,
    off_label: &str,
) {
    // The value (or what "off" means, such as "Original"), then a switch at
    // the end edge, as in GNOME's rows; a bare checkbox beside a greyed word
    // read as a disabled control.
    let mut on = value.is_some();
    let mut number = value.unwrap_or(default);
    ui.with_layout(dir::leading(Align::Center), |ui| {
        if on {
            ui.add(DragValue::new(&mut number).range(range).suffix(suffix));
        } else {
            ui.label(RichText::new(off_label).color(theme::palette(ui).text_weak));
        }
        widgets::switch(ui, &mut on);
    });
    *value = on.then_some(number);
}

fn rect_editor(ui: &mut egui::Ui, rect: &mut Rect) {
    for (label, value) in [
        ("x", &mut rect.x),
        ("y", &mut rect.y),
        ("w", &mut rect.w),
        ("h", &mut rect.h),
    ] {
        ui.label(RichText::new(label).weak());
        ui.add(DragValue::new(value).range(0..=16_384));
    }
}

/// The format, quality and size of a video made from a disc.
fn disc_video_rows(ui: &mut egui::Ui, opts: &mut Options) {
    row(ui, tr("option.output_format"), |ui| {
        combo(
            ui,
            "disc_format",
            &mut opts.disc_video_format,
            &[
                VideoFormat::Mp4,
                VideoFormat::Mkv,
                VideoFormat::Avi,
                VideoFormat::Webm,
                VideoFormat::Mpg,
            ],
            |f| f.label().to_owned(),
        );
    });
    quality_row(ui, &mut opts.quality);
    resolution_row(ui, &mut opts.resolution);
}

fn watermark_row(ui: &mut egui::Ui, edit: &mut Edit, corner_id: &str) {
    row(ui, tr("option.watermark"), |ui| {
        file_slot(
            ui,
            WATERMARK,
            &mut edit.watermark,
            &["png", "jpg", "jpeg", "webp", "bmp"],
        );
        if edit.watermark.is_some() {
            let mut corner = edit.watermark_corner.unwrap_or(Corner::BottomRight);
            combo(ui, corner_id, &mut corner, &Corner::ALL, |c| {
                c.label().to_owned()
            });
            edit.watermark_corner = Some(corner);
        }
    });
}

/// Asks for one file when `clicked` and returns it when it is chosen. `name`
/// tells the dialogs apart; no `exts` means any file.
fn choose_file(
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
fn take_one(ctx: &egui::Context, name: &str) -> Option<PathBuf> {
    picker::take(ctx, Id::unique(name))?.pop()
}

/// A file picker slot showing the chosen file with a clear button.
fn file_slot(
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

fn combo<T: PartialEq + Clone>(
    ui: &mut egui::Ui,
    id: &str,
    value: &mut T,
    choices: &[T],
    label: impl Fn(T) -> String,
) {
    #[cfg(debug_assertions)]
    if crate::devshot::wants_menu(id) {
        let button = ui.make_persistent_id(egui::IdSalt::new(id));
        egui::Popup::open_id(ui.ctx(), button.with("popup"));
    }
    ComboBox::from_id_salt(id)
        .selected_text(label(value.clone()))
        .show_ui(ui, |ui| {
            dir::menu(ui, |ui| {
                for choice in choices {
                    ui.selectable_value(value, choice.clone(), label(choice.clone()));
                }
            });
        });
}

/// One row of the language list: the flag, then the name, side by side from
/// the start edge in either direction. Laid out by hand so the two can never
/// overlap, whatever the direction of the name.
fn language_item(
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
fn flag_for(ui: &egui::Ui, rect: egui::Rect, code: Option<&str>) {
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

/// One job of the queue as a list row: its tool's tile, what it works on,
/// the tool and how it is going, then its progress and actions.
fn job_row(
    ui: &mut egui::Ui,
    job: &Job,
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
            job_controls(ui, job, cancel, remove, retry);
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
fn job_status(job: &Job, p: &theme::Palette) -> (String, egui::Color32) {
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
fn job_controls(
    ui: &mut egui::Ui,
    job: &Job,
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
            if job.spec.output.is_file() && icon(ui, icons::ARROW_SQUARE_OUT, tr("action.open")) {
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

fn opener() -> &'static str {
    if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    }
}

/// Opens a file with its default application.
fn open_path(path: &Path) {
    if let Err(e) = spawn_detached(opener(), [path]) {
        tracing::warn!(error = %e, "could not open file");
    }
}

/// Opens a web page in the default browser.
fn open_url(url: &str) {
    if let Err(e) = spawn_detached(opener(), [url]) {
        tracing::warn!(error = %e, "could not open web page");
    }
}

/// Opens the folder containing `path` in the system file manager.
fn reveal(path: &Path) {
    let dir = if path.is_dir() {
        path
    } else {
        path.parent().unwrap_or(path)
    };
    open_path(dir);
}

/// Shows a system notification; failures are only logged.
fn desktop_notification(title: &str, body: &str) {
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
fn shutdown_allowed(counts: &crate::queue::Counts) -> bool {
    counts.done > 0 && counts.failed == 0 && counts.running + counts.queued == 0
}

/// Powers the computer off (the user opted in and saw a countdown).
fn power_off() {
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

impl eframe::App for FmxApp {
    /// The window's background. eframe's default is near black, which shows
    /// through the 1 px seams between panels as dark lines in light mode.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    /// Everything that has to go on while the window is minimized or covered:
    /// eframe calls only this then, and otherwise before each [`Self::ui`].
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let requests: Vec<instance::Request> = self
            .requests
            .as_ref()
            .map(|rx| rx.try_iter().collect())
            .unwrap_or_default();
        for request in requests {
            self.handle_request(ctx, request);
        }
        if exec::take_minimize_request() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        self.queue
            .pump(self.settings.parallel_jobs, &self.toolbox, &self.notifier);
        self.check_after_done(ctx);
        self.poll_update(ctx);
        self.catch_close(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        #[cfg(debug_assertions)]
        crate::devshot::tick(&ctx);
        // Each call means the previous frame was drawn.
        match self.self_test_frames {
            Some(0) => {
                tracing::info!("self-test passed: the window opened and drew frames");
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                self.self_test_frames = None;
            }
            Some(left) => {
                self.self_test_frames = Some(left - 1);
                ctx.request_repaint();
            }
            None => {}
        }
        if self.welcome_step.is_none() {
            self.handle_input(&ctx);
        }
        self.sync_window_theme(&ctx);
        self.poll_link(&ctx);
        self.take_picked_files(&ctx);
        self.check_files(&ctx);
        self.poll_details();
        let p = theme::palette(ui);

        let page = self.page_title();
        let os_title = if page.is_empty() {
            tr("app.name").to_owned()
        } else {
            format!("{page} - {}", tr("app.name"))
        };
        if self.os_title != os_title {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Title(os_title.clone()));
            self.os_title = os_title;
        }
        widgets::window_bar(
            ui,
            if page.is_empty() {
                tr("app.name")
            } else {
                &page
            },
        );

        let bar = |fill| {
            egui::Frame::new()
                .fill(fill)
                .inner_margin(Margin::symmetric(14, 10))
        };
        // Like GNOME Settings, the sidebar runs the window's full height with
        // the app's name and Settings on top, and the content has no header bar:
        // an open tool is a page with its own back button. The queue makes way
        // for the tool's action bar and comes back once its jobs are added.
        let rail = ui.ctx().content_rect().width() < RAIL_BELOW;
        let panel = dir::start_panel(if rail { "tools_rail" } else { "tools" });
        let panel = if rail {
            panel.resizable(false).exact_size(RAIL_WIDTH)
        } else {
            panel.resizable(true).default_size(SIDEBAR_WIDTH)
        };
        panel
            .frame(bar(p.sidebar))
            .show(ui, |ui| dir::vertical(ui, |ui| self.sidebar(ui, rail)));
        if !self.in_editor {
            // An empty queue is a single line.
            if self.queue.jobs().is_empty() {
                egui::Panel::bottom("queue_empty")
                    .resizable(false)
                    .frame(bar(p.surface))
                    .show(ui, |ui| dir::vertical(ui, |ui| self.queue_panel(ui)));
            } else {
                egui::Panel::bottom("queue")
                    .resizable(true)
                    .default_size(QUEUE_HEIGHT)
                    .frame(bar(p.surface))
                    .show(ui, |ui| dir::vertical(ui, |ui| self.queue_panel(ui)));
            }
        }
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let rect = ui.max_rect();
            ui.painter().rect_filled(rect, CornerRadius::ZERO, p.panel);
            let p = theme::palette(ui);
            let mut in_editor = self.in_editor;
            egui::Panel::bottom("editor_actions")
                .frame(
                    egui::Frame::new()
                        .fill(p.surface)
                        .stroke(Stroke::new(1.0, p.border))
                        .inner_margin(Margin::symmetric(18, 10)),
                )
                .show_collapsible(ui, &mut in_editor, |ui| {
                    dir::vertical(ui, |ui| {
                        centered(ui, EDITOR_MAX_WIDTH, |ui| self.action_bar(ui));
                    });
                });
            // Opening a tool slides its page in over the tools, like a GNOME
            // subpage; another category fades in, rising or sinking the way
            // the sidebar's highlight moves.
            let depth = u8::from(self.in_editor);
            let order = if self.show_favorites {
                0
            } else {
                Category::ALL
                    .iter()
                    .position(|c| *c == self.category)
                    .unwrap_or_default()
                    + 1
            };
            let key = (
                self.tool,
                self.category,
                self.show_favorites,
                self.search.is_empty(),
            );
            widgets::navigation(ui, "main", depth, order, key, |ui, depth| {
                egui::Frame::new()
                    // The same top margin as the sidebar, so a page's header row
                    // lines up with the sidebar's.
                    .inner_margin(Margin {
                        left: 18,
                        right: 18,
                        top: 10,
                        bottom: 14,
                    })
                    .show(ui, |ui| {
                        dir::vertical(ui, |ui| {
                            if depth == 1 {
                                centered(ui, EDITOR_MAX_WIDTH, |ui| self.task_editor(ui));
                            } else {
                                self.tool_grid_header(ui);
                                let searching = !self.search.trim().is_empty();
                                let mut scroll = theme::page_scroll()
                                    .id_salt(browse_scroll_id(
                                        self.category,
                                        self.show_favorites,
                                        searching,
                                    ))
                                    .auto_shrink([false; 2]);
                                if self.reset_tool_scroll {
                                    scroll = scroll.vertical_scroll_offset(0.0);
                                    self.reset_tool_scroll = false;
                                }
                                scroll.show(ui, |ui| self.tool_grid(ui));
                            }
                        });
                    });
            });
        });
        self.settings_window(&ctx);
        self.media_info_window(&ctx);
        self.preview_window(&ctx);
        self.welcome_window(&ctx);
        self.preset_window(&ctx);
        self.image_preset_window(&ctx);
        self.shutdown_window(&ctx);
        self.leaving_window(&ctx);
        if let Some(result) = self
            .shortcut_result
            .as_ref()
            .and_then(|rx| rx.try_recv().ok())
        {
            self.shortcut_result = None;
            match result {
                Ok(_) => self.toasts.push(ToastKind::Success, tr("shortcut.created")),
                Err(error) => self.toasts.push(
                    ToastKind::Error,
                    trf("shortcut.failed", &[("error", &error.to_string())]),
                ),
            }
        }
        if let Some(id) = self.toasts.show(&ctx) {
            self.toast_action(id);
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if let Some(raw) = &self.unreadable_settings {
            // Keep the original; defaults must not replace it.
            storage.set_string(settings::UNREADABLE_KEY, raw.clone());
            return;
        }
        eframe::set_value(storage, STORAGE_KEY, &self.settings);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn header_description_keeps_the_first_sentence() {
        assert_eq!(
            first_sentence("Convert videos. Open “Output settings” for more."),
            "Convert videos."
        );
        assert_eq!(first_sentence("One sentence only."), "One sentence only.");
        assert_eq!(first_sentence("No full stop"), "No full stop");
        assert_eq!(first_sentence(""), "");
    }

    #[test]
    fn shutdown_needs_a_clean_finished_queue() {
        use crate::queue::Counts;
        let clean = Counts {
            queued: 0,
            running: 0,
            done: 2,
            failed: 0,
        };
        assert!(super::shutdown_allowed(&clean));
        assert!(!super::shutdown_allowed(&Counts { failed: 1, ..clean }));
        assert!(!super::shutdown_allowed(&Counts { queued: 1, ..clean }));
        assert!(!super::shutdown_allowed(&Counts {
            running: 1,
            ..clean
        }));
        assert!(!super::shutdown_allowed(&Counts { done: 0, ..clean }));
    }

    use super::*;

    #[test]
    fn stacked_editor_keeps_settings_near_the_files() {
        assert_eq!(stacked_files_help("Add files.", true), "");
        assert_eq!(stacked_files_help("Add files.", false), "Add files.");
    }

    fn test_app(ctx: &egui::Context) -> FmxApp {
        FmxApp::new(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            Launch {
                request: instance::Request::Focus,
                self_test: true,
                single_instance: false,
            },
        )
    }

    /// A picture to convert, queued and started, and where it will be saved.
    fn start_a_job(app: &mut FmxApp, dir: &Path) -> PathBuf {
        let input = dir.join("photo.png");
        image::RgbImage::new(8, 8).save(&input).unwrap();
        let output = dir.join("photo.bmp");
        app.queue.push(JobSpec {
            tool: Tool::ToImage(ImageFormat::Bmp),
            inputs: vec![input],
            url: None,
            output: output.clone(),
            options: Options::default(),
        });
        app.queue.is_running = true;
        output
    }

    /// eframe draws nothing while the window is minimized or covered.
    #[test]
    fn jobs_go_on_while_the_window_is_hidden() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        let dir = tempfile::tempdir().unwrap();
        let output = start_a_job(&mut app, dir.path());
        let mut frame = eframe::Frame::_new_kittest();
        for _ in 0..200 {
            eframe::App::logic(&mut app, &ctx, &mut frame);
            if app.queue.is_idle() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(app.queue.is_idle(), "the job never started");
        assert!(output.is_file());
    }

    /// What FMX answers when the person closes the window.
    fn close_window(ctx: &egui::Context, app: &mut FmxApp) -> Vec<egui::ViewportCommand> {
        let mut input = egui::RawInput::default();
        let window = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        window.events.push(egui::ViewportEvent::Close);
        let mut frame = eframe::Frame::_new_kittest();
        let mut output = ctx.run_ui(input, |ui| {
            eframe::App::logic(app, ui.ctx(), &mut frame);
            eframe::App::ui(app, ui, &mut frame);
        });
        output.textures_delta.clear();
        output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .clone()
    }

    #[test]
    fn closing_asks_first_while_jobs_are_unfinished() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.self_test_frames = None;
        let cancel = egui::ViewportCommand::CancelClose;
        assert!(
            !close_window(&ctx, &mut app).contains(&cancel),
            "nothing to lose"
        );
        let dir = tempfile::tempdir().unwrap();
        start_a_job(&mut app, dir.path());
        app.queue.is_running = false;
        assert!(close_window(&ctx, &mut app).contains(&cancel));
        assert_eq!(app.queue.counts().queued, 1, "nothing was stopped yet");
    }

    #[test]
    fn a_file_that_disappears_is_named_and_blocks_the_queue() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.tool = Tool::ToVideo(VideoFormat::Mp4);
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip.mp4");
        std::fs::write(&clip, []).unwrap();
        app.files = vec![clip.clone()];
        app.check_files(&ctx);
        assert_eq!(app.input_missing(), None);

        std::fs::remove_file(&clip).unwrap();
        app.check_files(&ctx);
        assert_eq!(app.input_missing(), None, "not looked up in every frame");
        app.files_checked = None;
        app.check_files(&ctx);
        let expected = trf("need.file_missing", &[("file", &"clip.mp4")]);
        assert_eq!(app.input_missing(), Some(expected));

        // Taking the file off the list is enough, without another look.
        app.files = vec![dir.path().to_path_buf()];
        assert_eq!(app.input_missing(), None);
    }

    #[test]
    fn a_file_deleted_just_before_adding_is_not_queued() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.tool = Tool::ToVideo(VideoFormat::Mp4);
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip.mp4");
        std::fs::write(&clip, []).unwrap();
        app.files = vec![clip.clone()];
        app.check_files(&ctx);
        std::fs::remove_file(&clip).unwrap();
        assert_eq!(app.input_missing(), None, "the last look is still used");
        app.enqueue(&ctx);
        assert!(app.queue.jobs().is_empty());
        assert_eq!(
            app.files,
            std::slice::from_ref(&clip),
            "kept, to be corrected"
        );

        std::fs::write(&clip, []).unwrap();
        app.enqueue(&ctx);
        assert_eq!(app.queue.jobs().len(), 1);
    }

    /// Waits until the dialog called `name`, which chose `files`, is closed.
    #[cfg(target_os = "linux")]
    fn close_dialog(ctx: &egui::Context, name: Id, files: Vec<PathBuf>) {
        picker::open(ctx, name, || Some(files));
        std::thread::sleep(Duration::from_millis(200));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dialogs_of_the_last_batch_do_not_change_the_next_one() {
        let ctx = egui::Context::default();
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("clip.mp4");
        std::fs::write(&clip, []).unwrap();
        for (name, kept) in [
            (Id::unique(SUBTITLE), false),
            (Id::unique(WATERMARK), false),
            (Id::unique("sound"), true),
        ] {
            let mut app = test_app(&ctx);
            app.tool = Tool::ToVideo(VideoFormat::Mp4);
            app.files = vec![clip.clone()];
            close_dialog(&ctx, name, vec!["chosen".into()]);
            app.enqueue(&ctx);
            assert_eq!(app.queue.jobs().len(), 1);
            assert_eq!(picker::take(&ctx, name).is_some(), kept, "{name:?}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_a_folder_with_too_many_files_is_cut() {
        let ctx = egui::Context::default();
        let dir = tempfile::tempdir().unwrap();
        let (first, last) = (dir.path().join("a.mp4"), dir.path().join("b.mp4"));
        std::fs::write(&first, []).unwrap();
        std::fs::write(&last, []).unwrap();
        for (folder, count, cut) in [
            (true, MAX_SCAN_FILES, false),
            (true, MAX_SCAN_FILES + 1, true),
            (false, MAX_SCAN_FILES + 1, false),
        ] {
            // The same file many times stands for a folder full of files.
            let mut paths = vec![first.clone(); count];
            paths[count - 1] = last.clone();
            let mut app = test_app(&ctx);
            app.toolbox = Toolbox::default();
            app.tool = Tool::ToVideo(VideoFormat::Mp4);
            let name = if folder {
                app.folder_dialog()
            } else {
                app.input_dialog()
            };
            close_dialog(&ctx, name, paths);
            app.take_picked_files(&ctx);
            assert_eq!(app.files.contains(&last), !cut, "{count} files");
            assert_eq!(app.toasts.len(), usize::from(cut), "{count} files");
        }
    }

    #[test]
    fn input_folder_scan_keeps_supported_files_in_sorted_order() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("nested");
        std::fs::create_dir(&nested).unwrap();
        let image = dir.path().join("photo.PNG");
        let video = nested.join("clip.mp4");
        std::fs::write(&image, []).unwrap();
        std::fs::write(&video, []).unwrap();
        std::fs::write(dir.path().join("other.txt"), []).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.path(), nested.join("loop")).unwrap();
        let mut expected = vec![image, video];
        expected.sort();
        assert_eq!(
            scan_input_folder(dir.path().to_path_buf(), InputKind::Slides, 100),
            expected
        );
        let limited = scan_input_folder(dir.path().to_path_buf(), InputKind::Slides, 1);
        assert_eq!(limited.len(), 1, "never more than the limit");
        // Both files side by side, too: the limit counts files, not folders.
        std::fs::write(dir.path().join("second.png"), []).unwrap();
        let limited = scan_input_folder(dir.path().to_path_buf(), InputKind::Slides, 1);
        assert_eq!(limited.len(), 1, "never more than the limit");
    }

    #[test]
    fn search_stays_inside_sidebar_while_typing_and_clearing() {
        for width in [120.0, 180.0, 232.0, 320.0] {
            for align in [Align::Min, Align::Max] {
                for dark in [false, true] {
                    let ctx = egui::Context::default();
                    icons::install(&ctx);
                    if dark {
                        ctx.set_visuals(egui::Visuals::dark());
                    } else {
                        ctx.set_visuals(egui::Visuals::light());
                    }
                    let mut text = String::new();
                    for frame in 0..5 {
                        let events = match frame {
                            1 => vec![egui::Event::Text("a".into())],
                            2 => vec![egui::Event::Text(" very long search query".repeat(20))],
                            _ => vec![],
                        };
                        ctx.run_ui(egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
                            events,
                            ..Default::default()
                        }, |ui| {
                            ui.allocate_ui_with_layout(egui::vec2(width, 60.0), egui::Layout::top_down(align), |ui| {
                                let bounds = ui.available_rect_before_wrap();
                                let (search, _) = tool_search(ui, &mut text);
                                if frame == 0 { search.request_focus(); }
                                assert!(search.rect.left() >= bounds.left() - 0.5 && search.rect.right() <= bounds.right() + 0.5,
                                    "width={width}, frame={frame}, search={:?}, bounds={bounds:?}", search.rect);
                                assert!(ui.min_rect().width() <= width + 0.5,
                                    "search row grew beyond sidebar: width={width}, frame={frame}, row={:?}", ui.min_rect());
                            });
                        }).textures_delta.clear();
                        if frame == 1 {
                            assert_eq!(text, "a");
                        }
                        if frame == 2 {
                            assert!(text.len() > 100);
                            text.clear();
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn settings_dialog_switches_navigation_between_narrow_and_wide_windows() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx);
        app.show_settings = true;
        theme::apply(&ctx, ThemeChoice::Light, true);
        ctx.enable_accesskit();

        // Reuse the context to cover resizing in both directions.
        for (size, compact) in [
            ([360.0, 480.0], true),
            ([900.0, 700.0], false),
            ([360.0, 480.0], true),
        ] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size.into());
            for frame in 0..4 {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| app.settings_window(ui.ctx()),
                );
                output.textures_delta.clear();
                if frame != 3 {
                    continue;
                }
                let dialog = ctx
                    .memory(|memory| memory.area_rect(Id::unique("settings_dialog")))
                    .expect("settings dialog is rendered");
                assert!(
                    screen.contains_rect(dialog),
                    "{dialog:?} outside {screen:?}"
                );

                let tree = output.platform_output.accesskit_update.unwrap();
                let nodes: Vec<_> = tree.nodes.iter().map(|(_, node)| node).collect();
                let section_picker = nodes.iter().any(|node| {
                    node.role() == egui::Role::ComboBox
                        && node.value() == Some(app.settings_tab.label())
                });
                assert_eq!(section_picker, compact, "window size {size:?}");
                let tabs: Vec<_> = nodes
                    .iter()
                    .filter(|node| node.role() == egui::Role::Tab)
                    .collect();
                assert_eq!(tabs.len(), if compact { 0 } else { SettingsTab::ALL.len() });
                for tab in SettingsTab::ALL {
                    assert_eq!(
                        tabs.iter().any(|node| node.label() == Some(tab.label())),
                        !compact,
                        "sidebar section {} at {size:?}",
                        tab.label(),
                    );
                }
                // The language selector proves the preferences page also rendered.
                assert_eq!(
                    nodes
                        .iter()
                        .filter(|node| node.role() == egui::Role::ComboBox)
                        .count(),
                    if compact { 2 } else { 1 },
                );
            }
        }
    }

    #[test]
    fn settings_sections_stay_within_screen_at_small_logical_sizes() {
        // At the minimum 760x520 window, these smaller logical sizes also
        // represent roughly 2x and 1.5x UI zoom.
        for size in [
            [380.0, 260.0],
            [507.0, 347.0],
            [760.0, 520.0],
            [900.0, 700.0],
        ] {
            for tab in SettingsTab::ALL {
                let ctx = egui::Context::default();
                let mut app = test_app(&ctx);
                app.show_settings = true;
                app.settings_tab = tab;
                theme::apply(&ctx, ThemeChoice::Light, true);
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size.into());
                for _ in 0..4 {
                    ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(screen),
                            ..Default::default()
                        },
                        |ui| app.settings_window(ui.ctx()),
                    )
                    .textures_delta
                    .clear();
                }
                let bounds = ctx
                    .memory(|m| m.area_rect(Id::unique("settings_dialog")))
                    .unwrap();
                assert!(
                    screen.contains_rect(bounds),
                    "tab={tab:?}, size={size:?}, bounds={bounds:?}"
                );
            }
        }
    }

    #[test]
    fn editor_panels_stay_within_available_space() {
        for size in [
            [500.0, 300.0],
            [760.0, 320.0],
            [900.0, 320.0],
            [900.0, 450.0],
            [1100.0, 500.0],
        ] {
            for tool in [
                Tool::PdfMerge,
                Tool::Trim,
                Tool::Download,
                Tool::DiscToIso,
                Tool::RemoveImageMetadata,
            ] {
                let ctx = egui::Context::default();
                let mut app = test_app(&ctx);
                app.tool = tool;
                theme::apply(&ctx, ThemeChoice::Light, true);
                for _ in 0..4 {
                    ctx.run_ui(egui::RawInput::default(), |ui| {
                        let bounds = egui::Rect::from_min_size(ui.cursor().min, size.into());
                        let response = ui
                            .scope_builder(egui::UiBuilder::new().max_rect(bounds), |ui| {
                                app.task_editor(ui)
                            });
                        assert!(
                            response.response.rect.width() <= size[0] + 1.0
                                && response.response.rect.height() <= size[1] + 1.0,
                            "tool={tool:?}, size={size:?}, bounds={bounds:?}, response={:?}",
                            response.response.rect
                        );
                    })
                    .textures_delta
                    .clear();
                }
            }
        }
    }

    #[test]
    fn welcome_pages_fit_small_and_large_windows() {
        for size in [[360.0, 480.0], [900.0, 700.0]] {
            for theme in [ThemeChoice::Light, ThemeChoice::Dark] {
                let ctx = egui::Context::default();
                icons::install(&ctx);
                theme::apply(&ctx, theme, true);
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size.into());
                for step in 0..4 {
                    let mut bounds = egui::Rect::NOTHING;
                    for _ in 0..4 {
                        let input = egui::RawInput {
                            screen_rect: Some(screen),
                            ..Default::default()
                        };
                        ctx.run_ui(input, |ui| {
                            bounds = welcome_dialog(ui.ctx(), step, None).response.rect;
                        })
                        .textures_delta
                        .clear();
                    }
                    assert!(
                        screen.contains_rect(bounds),
                        "page {step}: {bounds:?} outside {screen:?}"
                    );
                    assert!(ctx.memory(|memory| memory.focused().is_some()));
                }
            }
        }
    }

    #[test]
    fn media_info_stays_centered_and_bounded_with_long_metadata() {
        for size in [egui::vec2(800.0, 600.0), egui::vec2(360.0, 480.0)] {
            let ctx = egui::Context::default();
            icons::install(&ctx);
            let (_, rx) = mpsc::channel();
            let dialog = MediaInfoDialog {
                name: "A very long media filename ".repeat(20),
                bytes: Some(69_100_000),
                result: Some(Ok(MediaInfoDetails {
                    info: crate::probe::MediaInfo {
                        duration_s: Some(325.6),
                        width: Some(640),
                        height: Some(360),
                        fps: Some(29.97),
                        streams: vec![
                            crate::probe::StreamInfo {
                                kind: "audio".into(),
                                codec: Some("Very long codec name ".repeat(8)),
                                sample_rate: Some(48000),
                                channels: Some(2),
                                ..Default::default()
                            };
                            5
                        ],
                        stream_count: 5,
                        bitrate_bps: Some(1_000_000),
                        has_video: true,
                        has_audio: true,
                        ..Default::default()
                    },
                    text: "Long technical metadata ".repeat(10_000),
                })),
                rx,
            };
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let mut bounds = egui::Rect::NOTHING;
            for _ in 0..4 {
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| {
                    bounds = media_info_dialog(ui.ctx(), &dialog).response.rect;
                })
                .textures_delta
                .clear();
            }
            assert!(
                screen.contains_rect(bounds),
                "{bounds:?} outside {screen:?}"
            );
            assert!(
                (bounds.center() - screen.center()).length() < 2.0,
                "dialog {bounds:?} is not centered in {screen:?}"
            );
        }
    }

    #[test]
    fn clock_formats_minutes_and_hours() {
        assert_eq!(clock(Duration::from_secs(5)), "0:05");
        assert_eq!(clock(Duration::from_secs(125)), "2:05");
        assert_eq!(clock(Duration::from_secs(3725)), "1:02:05");
    }

    #[test]
    fn sizes_use_readable_units() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(12_400_000), "12.4 MB");
        assert_eq!(human_size(3_000_000_000), "3.0 GB");
    }

    #[test]
    fn markdown_marks_are_removed() {
        assert_eq!(
            plain_markdown("**Faster** `ffmpeg` and [the docs](https://x.y) [x]"),
            "Faster ffmpeg and the docs [x]"
        );
    }

    #[test]
    fn card_detail_only_adds_what_the_name_lacks() {
        assert_eq!(card_detail(Tool::ToVideo(VideoFormat::Mp4)), "");
        assert_eq!(card_detail(Tool::ToVideo(VideoFormat::Mp4Hevc)), "");
        assert_eq!(card_detail(Tool::ToImage(ImageFormat::Jxl)), ".jxl");
        assert_eq!(card_detail(Tool::JoinImages), "");
    }

    #[test]
    fn search_matches_multiple_words_categories_and_formats() {
        assert!(tool_matches_search(
            Tool::RecordAudio,
            &["sound".to_owned(), "record".to_owned()]
        ));
        assert!(tool_matches_search(
            Tool::ToImage(ImageFormat::Jxl),
            &["image".to_owned(), "jxl".to_owned()]
        ));
        assert!(!tool_matches_search(
            Tool::ToImage(ImageFormat::Jxl),
            &["video".to_owned(), "jxl".to_owned()]
        ));
    }

    #[test]
    fn formats_line_lists_a_few_extensions() {
        assert!(formats_line(InputKind::Pdf).contains("PDF"));
        assert!(formats_line(InputKind::Media).ends_with("…"));
        assert!(formats_line(InputKind::Folder).is_empty());
    }

    #[test]
    fn eta_needs_some_progress() {
        assert_eq!(time_left(Duration::from_secs(10), 0.01), None);
        assert_eq!(
            time_left(Duration::from_secs(10), 0.5),
            Some(Duration::from_secs(10))
        );
        assert_eq!(time_left(Duration::from_secs(10), 1.0), None);
    }

    #[test]
    fn rotate_tool_has_inline_preview() {
        assert_eq!(
            inline_preview_mode(Tool::Rotate),
            Some(PreviewMode::ROTATION)
        );
    }
}

#[cfg(test)]
mod browsing_tests {
    use super::*;
    #[test]
    fn collapsed_formats_and_task_groups_remain_searchable() {
        assert!(tool_matches_search(
            Tool::ToVideo(VideoFormat::Swf),
            &["swf".into(), "video".into()]
        ));
        assert!(tool_matches_search(
            Tool::ToAudio(AudioFormat::Ape),
            &["ape".into(), "audio".into()]
        ));
        assert!(tool_matches_search(
            Tool::AudioDenoise,
            &["audio".into(), "clean".into()]
        ));
        assert!(!tool_matches_search(
            Tool::ToAudio(AudioFormat::Mp3),
            &["clean".into()]
        ));
        assert!(tool_matches_search(
            Tool::Trim,
            &["trim".into(), "audio".into()]
        ));
    }
    #[test]
    fn back_navigation_restores_the_same_browsing_scroll_state() {
        assert_ne!(
            browse_scroll_id(Category::Video, false, false),
            browse_scroll_id(Category::Audio, false, false)
        );
        assert_eq!(
            browse_scroll_id(Category::Video, false, true),
            browse_scroll_id(Category::Audio, false, true)
        );
        assert_eq!(
            browse_scroll_id(Category::Video, true, false),
            browse_scroll_id(Category::Audio, true, false)
        );
        assert_ne!(
            browse_scroll_id(Category::Video, true, false),
            browse_scroll_id(Category::Video, false, true)
        );
    }
}
