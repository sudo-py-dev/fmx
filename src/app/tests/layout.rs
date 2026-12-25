//! Everything stays inside the window, at any size.
use super::*;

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

/// Run by the next test in a process of its own: the language is global.
#[test]
#[ignore = "helper process"]
fn welcome_text_in_every_language() {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, crate::MIN_SIZE.into());
    let mut cut = Vec::new();
    for (code, _) in i18n::languages() {
        i18n::set_language(Some(code));
        for step in 0..WELCOME_PAGES {
            let ctx = egui::Context::default();
            icons::install(&ctx);
            theme::apply(&ctx, ThemeChoice::Light, true);
            let mut shapes = Vec::new();
            let mut bounds = egui::Rect::NOTHING;
            for _ in 0..4 {
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let mut offer = true;
                let mut output = ctx.run_ui(input, |ui| {
                    let offer = (step + 1 == WELCOME_PAGES).then_some(&mut offer);
                    bounds = welcome_dialog(ui.ctx(), step, offer).response.rect;
                });
                output.textures_delta.clear();
                shapes = output.shapes;
            }
            assert!(screen.contains_rect(bounds), "{code} {step}: {bounds:?}");
            for shape in shapes {
                if let egui::Shape::Text(text) = &shape.shape
                    && !shape
                        .clip_rect
                        .expand(1.0)
                        .contains_rect(text.visual_bounding_rect())
                {
                    let below = text.visual_bounding_rect().bottom() - shape.clip_rect.bottom();
                    cut.push(format!("{code} {step} by {below}: {}", text.galley.text()));
                }
            }
        }
    }
    assert!(cut.is_empty(), "{cut:#?}");
}

#[test]
fn no_welcome_text_is_cut_in_the_smallest_window() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["welcome_text_in_every_language", "--ignored", "--nocapture"])
        .output()
        .unwrap();
    let told = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{told}");
}

#[test]
fn media_info_stays_centered_and_bounded_with_long_metadata() {
    for size in [egui::vec2(800.0, 600.0), egui::vec2(360.0, 480.0)] {
        let ctx = egui::Context::default();
        icons::install(&ctx);
        let (_, rx) = mpsc::channel();
        let dialog = MediaInfoDialog {
            name: "A very long media filename ".repeat(20),
            bytes: Arc::new(OnceLock::from(69_100_000)),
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
