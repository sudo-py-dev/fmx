//! The egui front end: tool sidebar, task editor, and job queue.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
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
use crate::disk;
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

#[cfg(test)]
mod browsing_tests;
mod capture_rows;
mod closing;
mod download_rows;
mod editor;
mod file_list;
mod image_presets;
mod inline_preview;
mod inputs;
mod link_view;
mod media_info;
mod media_rows;
mod options_panel;
mod picking;
mod presets;
mod queue_view;
mod ready;
mod rows;
mod settings_pages;
mod settings_programs;
mod settings_window;
mod sidebar;
mod start;
mod steps;
mod system;
#[cfg(test)]
mod tests;
mod tool_grid;
mod updates;
mod welcome;

use capture_rows::*;
use closing::*;
use download_rows::*;
use image_presets::*;
use inline_preview::*;
use inputs::*;
use link_view::*;
use media_info::*;
use media_rows::*;
pub(crate) use picking::*;
use presets::*;
use rows::*;
use settings_programs::*;
use settings_window::*;
use steps::*;
use system::*;
use tool_grid::*;
use updates::*;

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

pub struct FmxApp {
    settings: Settings,
    queue: Queue,
    toolbox: Toolbox,
    tool: Tool,
    files: Vec<PathBuf>,
    /// Files on their way into the list.
    adding: disk::Line<(), files::Added>,
    /// Jobs on their way into the queue.
    planning: disk::Line<planning::Claimed, planning::Planned>,
    /// What the last look at the disk found.
    look: files::Look,
    looking: disk::Line<(), files::Look>,
    /// When the disk was last asked, and about what.
    files_checked: Option<(Instant, files::LookKey)>,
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

    fn handle_input(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            self.add_files(dropped, true, ctx);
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

    // ── After-done actions ──────────────────────────────────────────────

    // ── Closing ─────────────────────────────────────────────────────────

    // ── Toolbar ─────────────────────────────────────────────────────────

    /// "Change…" (and "Same folder" or "Reset" once changed) beside the
    /// sentence that says where the files will be saved.
    /// How wide [`Self::output_dir_picker`] draws its buttons.
    fn output_dir_picker_width(&self, ui: &egui::Ui) -> f32 {
        let change =
            widgets::button_width(ui, Some(icons::FOLDER), tr("action.change"), Size::Small);
        match self.settings.output_dir {
            Some(_) => {
                let (icon, label) = self.output_dir_reset_label();
                change
                    + ui.spacing().item_spacing.x
                    + widgets::button_width(ui, Some(icon), label, Size::Small)
            }
            None => change,
        }
    }

    fn output_dir_reset_label(&self) -> (&'static str, &'static str) {
        if jobs::saves_beside_source(self.tool) {
            (icons::FOLDER_OPEN, tr("action.same_folder"))
        } else {
            (icons::X, tr("action.reset"))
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
        if self.settings.output_dir.is_some() {
            let (icon, label) = self.output_dir_reset_label();
            let hint = if jobs::saves_beside_source(self.tool) {
                tr("hint.output_same_folder")
            } else {
                tr("hint.output_reset")
            };
            if widgets::button(ui, Some(icon), label, Kind::Ghost, Size::Small)
                .on_hover_text(hint)
                .clicked()
            {
                self.settings.output_dir = None;
            }
        }
    }

    // ── Sidebar ─────────────────────────────────────────────────────────

    // ── Tool grid ───────────────────────────────────────────────────────

    // ── Task editor ─────────────────────────────────────────────────────

    // ── Link details (video downloader) ─────────────────────────────────

    // ── Queue ───────────────────────────────────────────────────────────

    // ── Windows ─────────────────────────────────────────────────────────

    // ── Updates ─────────────────────────────────────────────────────────
}

/// A small dialog over the dimmed window; all have the same space inside.
fn dialog_box(ctx: &egui::Context, id: &str) -> egui::Modal {
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(Margin::same(20));
    egui::Modal::new(Id::unique(id)).frame(frame)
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

mod files;
mod planning;
#[path = "tag_editor.rs"]
mod tag_editor;
/// Whether the tool has any settings to show.
#[path = "tool_options.rs"]
mod tool_options;

/// A file size such as `12.4 MB` (decimal units, like file managers).
fn human_size(bytes: u64) -> String {
    download::human_bytes(bytes as f64)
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
        self.poll_disk(ctx);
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
