use super::*;

/// `icon_button` already shows its label as a tooltip; a second
/// `on_hover_text` stacks another tooltip under it.
#[test]
fn icon_buttons_do_not_add_a_second_tooltip() {
    let mut doubled = Vec::new();
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
    let mut stack = vec![std::path::PathBuf::from(dir)];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().is_none_or(|ext| ext != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for (at, marker) in text.match_indices("icon_button(") {
                let rest = &text[at + marker.len()..];
                let mut depth = 1usize;
                let Some(end) = rest.char_indices().find_map(|(i, c)| {
                    match c {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    (depth == 0).then_some(i)
                }) else {
                    continue;
                };
                if rest[end + 1..].trim_start().starts_with(".on_hover_text(") {
                    let line = text[..at].lines().count();
                    doubled.push(format!("{}:{line}", path.display()));
                }
            }
        }
    }
    assert!(doubled.is_empty(), "duplicate tooltips at {doubled:?}");
}

#[test]
fn preference_controls_fit_below_wrapped_text_in_narrow_rows() {
    let ctx = egui::Context::default();
    crate::icons::install(&ctx);
    for frame in 0..3 {
        ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(240.0, 300.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    let mut control = Rect::NOTHING;
                    let title = "A preference with a long title that wraps";
                    let subtitle = "A longer explanation for this preference.";
                    let row = pref_row(ui, title, subtitle, |ui| {
                        control = ui
                            .add_sized([180.0, 32.0], egui::Button::new("Control"))
                            .rect;
                    })
                    .rect;
                    let width = row.width() - ROW_PAD * 2.0;
                    let title_height = ui
                        .painter()
                        .layout(
                            title.to_owned(),
                            TextStyle::Body.resolve(ui.style()),
                            Color32::WHITE,
                            width,
                        )
                        .size()
                        .y;
                    let subtitle_height = ui
                        .painter()
                        .layout(
                            subtitle.to_owned(),
                            TextStyle::Small.resolve(ui.style()),
                            Color32::WHITE,
                            width,
                        )
                        .size()
                        .y;
                    if frame > 0 {
                        assert!(
                            control.top()
                                >= row.top() + 12.0 + title_height + 2.0 + subtitle_height
                        );
                        assert!(
                            row.contains_rect(control),
                            "control {control:?} outside row {row:?}"
                        );
                    }
                },
            );
        })
        .textures_delta
        .clear();
    }
}

#[test]
fn collapsible_section_runs_in_context() {
    let ctx = egui::Context::default();
    let mut called = false;
    ctx.run_ui(egui::RawInput::default(), |ui| {
        collapsible_section(
            ui,
            "test_section",
            Some(crate::icons::SLIDERS),
            "Output settings",
            Some("Badge"),
            |_ui| {
                called = true;
            },
        );
    })
    .textures_delta
    .clear();
    // By default closed, so closure was not called yet.
    assert!(!called);
}

#[test]
fn paint_chevron_runs_without_panic() {
    let ctx = egui::Context::default();
    ctx.run_ui(egui::RawInput::default(), |ui| {
        let painter = ui.painter();
        paint_chevron(
            painter,
            Pos2::new(50.0, 50.0),
            10.0,
            0.5,
            Stroke::new(1.8, Color32::WHITE),
        );
    })
    .textures_delta
    .clear();
}
