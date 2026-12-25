//! Settings of the recorder and of screenshots.
use super::*;

/// The screen recorder's options.
/// The moments Extract Frames saves, in one row: a removable chip for each,
/// then a field to type more (Enter adds them).
pub(super) fn frame_times_rows(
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
pub(super) fn area_rows(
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
pub(super) fn screenshot_rows(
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
pub(super) fn record_rows(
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
