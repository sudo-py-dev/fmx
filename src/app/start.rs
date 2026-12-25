//! Starting FMX, and what later starts and the right-click menu ask for.
use super::*;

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
        let notifier: Notifier = Arc::new(move || ctx.request_repaint());
        let mut app = Self {
            tool: settings.last_tool,
            queue: Queue::new(),
            toolbox,
            files: Vec::new(),
            adding: disk::Line::new(Arc::clone(&notifier)),
            planning: disk::Line::new(Arc::clone(&notifier)),
            look: files::Look::default(),
            looking: disk::Line::new(Arc::clone(&notifier)),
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
            notifier,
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
            // A screenshot run closes by itself, with jobs or without.
            may_close: cfg!(debug_assertions) && std::env::var_os("FMX_SCREENSHOT").is_some(),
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
        app.wait_for_disk(&cc.egui_ctx);
        #[cfg(debug_assertions)]
        if crate::devshot::wants_enqueue() && app.can_enqueue() {
            app.enqueue(&cc.egui_ctx);
            app.wait_for_disk(&cc.egui_ctx);
            if crate::devshot::wants_running() && app.tool == Tool::Record {
                // The longest recorder detail: time, size and the frame warning.
                let detail = trf(
                    "record.recording",
                    &[
                        ("time", &"12:34"),
                        ("size", &i18n::measure("812.4 MB".to_owned())),
                    ],
                );
                let detail = format!("{detail} · {}", tr("record.dropping_frames"));
                app.queue.pretend_running(0, None, Some(detail));
            } else if crate::devshot::wants_running() {
                // A download's own detail line, and a step of unknown length.
                let done = trf(
                    "download.progress_of",
                    &[
                        ("done", &i18n::measure("3.1 MB".to_owned())),
                        ("total", &i18n::measure("7.8 MB".to_owned())),
                    ],
                );
                let left = trf("download.left", &[("time", &"0:08")]);
                let speed = i18n::measure("551.9 KB/s".to_owned());
                let detail = format!("{done} · {speed} · {left}");
                app.queue.pretend_running(0, Some(0.42), Some(detail));
                app.queue
                    .pretend_running(1, None, Some(tr("download.step_merge").to_owned()));
            }
        }
        app
    }

    /// Acts on a start of FMX: this one's command line, or a later one's.
    pub(super) fn handle_request(&mut self, ctx: &egui::Context, request: instance::Request) {
        tracing::info!(?request, "request");
        match request {
            instance::Request::Focus => {}
            instance::Request::Tool { tool, files } => {
                self.select_tool(tool);
                self.add_files(files, true, ctx);
            }
            instance::Request::Open(files) => self.open_files(files, ctx),
            instance::Request::Convert { target, files } => {
                // No clip, crop or watermark: those were set for some other files.
                let options = Options {
                    edit: Edit::default(),
                    ..self.settings.options.clone()
                };
                self.quick_convert(files, options, ctx, move |file| {
                    shell::tool_for(&target, file)
                });
            }
            instance::Request::Preset { id, files } => self.run_preset(id, files, ctx),
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// Keeps the right-click menu pointing at this FMX in its language. In the
    /// background: `reg.exe` takes a moment. FMX never adds the menu unasked:
    /// on the first start the welcome guide offers it, otherwise it is in
    /// Settings. On Windows the installer asks instead (or Settings, for the zip).
    pub(super) fn setup_shell_menu(&mut self) {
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
}
