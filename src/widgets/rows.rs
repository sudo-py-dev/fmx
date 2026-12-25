//! Preference rows, switches and step numbers.
use super::*;

pub(super) const SWITCH_SIZE: Vec2 = Vec2::new(46.0, 26.0);
/// A preference row's inner margin on the start and end edges.
pub(super) const ROW_PAD: f32 = 14.0;
/// The gap between a row's text and its controls.
pub(super) const ROW_GAP: f32 = 16.0;
pub(super) const ROW_MIN_HEIGHT: f32 = 52.0;

/// An on/off switch like GNOME's, its knob sliding to the end edge when on.
pub fn switch(ui: &mut egui::Ui, on: &mut bool) -> Response {
    let p = theme::palette(ui);
    let (rect, mut response) = ui.allocate_exact_size(SWITCH_SIZE, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(egui::Role::Switch, true, *on, ""));
    if ui.is_rect_visible(rect) {
        let t = animate(ui, response.id, *on, MOTION);
        let hover = animate(ui, response.id.with("hover"), response.hovered(), MOTION);
        let off = mix(p.control_pressed, p.text_weak, hover * 0.25);
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(255), mix(off, p.accent, t));
        let radius = rect.height() / 2.0 - 3.0;
        let start = rect.left() + rect.height() / 2.0;
        let end = rect.right() - rect.height() / 2.0;
        let x = start + (end - start) * if dir::is_rtl() { 1.0 - t } else { t };
        let knob = Pos2::new(x, rect.center().y);
        painter.circle_filled(
            knob + Vec2::new(0.0, 1.0),
            radius,
            Color32::from_black_alpha(40),
        );
        painter.circle_filled(knob, radius, Color32::WHITE);
        if response.has_focus() {
            painter.rect_stroke(
                rect.expand(FOCUS_RING),
                CornerRadius::same(255),
                Stroke::new(FOCUS_RING, p.accent.gamma_multiply(0.5)),
                StrokeKind::Outside,
            );
        }
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// One row of a libadwaita preferences list: a title with an optional
/// one-line description on the start edge, and `controls`, in reading
/// order, against the end edge. Rows after the first get a hairline above.
pub fn pref_row(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: &str,
    controls: impl FnOnce(&mut egui::Ui),
) -> Response {
    let p = theme::palette(ui);
    let id = ui.next_auto_id().with("pref_row");
    let first = ui.min_rect().height() < 1.0;
    let width = ui.available_width();
    // The controls' size from the last frame, to know how much room the text
    // gets and how tall the row must be for controls that stack.
    let controls_size: Vec2 = ui
        .data(|d| d.get_temp(id))
        .unwrap_or(Vec2::new(160.0, BUTTON_HEIGHT));
    let controls_width = controls_size.x;
    let stacked = width < ROW_PAD * 2.0 + ROW_GAP + controls_width + 120.0;
    let text_width = if stacked {
        (width - ROW_PAD * 2.0).max(1.0)
    } else {
        width - ROW_PAD * 2.0 - ROW_GAP - controls_width
    };
    let body = TextStyle::Body.resolve(ui.style());
    let small = TextStyle::Small.resolve(ui.style());
    let wrapped = |text: &str, font: FontId, color: Color32| {
        ui.painter()
            .layout(text.to_owned(), font, color, text_width)
    };
    let title_g = wrapped(title, body, p.text);
    let sub_g = (!subtitle.is_empty()).then(|| wrapped(subtitle, small, p.text_weak));
    let text_height = title_g.size().y + sub_g.as_ref().map_or(0.0, |g| 2.0 + g.size().y);
    let height = if stacked {
        (text_height + controls_size.y + 28.0).max(ROW_MIN_HEIGHT)
    } else {
        (text_height + 24.0)
            .max(controls_size.y + 16.0)
            .max(ROW_MIN_HEIGHT)
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    if !first {
        row_divider(ui, rect);
    }
    let mut y = if stacked {
        rect.top() + 12.0
    } else {
        rect.center().y - text_height / 2.0
    };
    let x = |w: f32| dir::mirror_x(rect, rect.left() + ROW_PAD, w);
    let title_w = title_g.size().x;
    let title_h = title_g.size().y;
    ui.painter()
        .galley(Pos2::new(x(title_w), y), title_g, p.text);
    y += title_h + 2.0;
    if let Some(g) = sub_g {
        ui.painter()
            .galley(Pos2::new(x(g.size().x), y), g, p.text_weak);
    }
    // Laid out from the start edge of a space as big as the controls were,
    // centred in the row by hand: egui centres a nested block by its
    // starting height, so a stack of controls would run off the row.
    let area = rect.shrink2(Vec2::new(ROW_PAD, 0.0));
    let x = dir::mirror_x(area, area.right() - controls_width, controls_width);
    let center_y = if stacked {
        rect.bottom() - 8.0 - controls_size.y / 2.0
    } else {
        area.center().y
    };
    let half = controls_size.y.min(area.height()) / 2.0;
    let slot = Rect::from_x_y_ranges(x..=x + controls_width, center_y - half..=center_y + half);
    let mut end = ui.new_child(egui::UiBuilder::new().max_rect(slot).layout(dir::column()));
    let used = end.horizontal(controls).response.rect.size();
    if (used - controls_size).abs().max_elem() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, used));
        ui.ctx().request_repaint();
    }
    response
}

/// A compact row for a list of items, such as the queue, split from the one
/// above by a hairline and flush with the list's edges: an
/// icon tile, a title and a subtitle each kept to one line (cut short with
/// "…"), and controls at the end. The response covers the text, for hover
/// details.
pub fn list_row(
    ui: &mut egui::Ui,
    art: Art,
    title: &str,
    subtitle: &str,
    subtitle_color: Color32,
    controls: impl FnOnce(&mut egui::Ui),
) -> Response {
    const TILE: f32 = 30.0;
    const HEIGHT: f32 = 50.0;
    let p = theme::palette(ui);
    let id = ui.next_auto_id().with("list_row");
    let first = ui.min_rect().height() < 1.0;
    let width = ui.available_width();
    let controls_width: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(120.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, HEIGHT), Sense::hover());
    if !first {
        row_divider(ui, rect);
    }
    let inner = rect;
    // The tile at the start edge.
    let tile_x = dir::mirror_x(inner, inner.left(), TILE);
    let tile = Rect::from_min_size(
        Pos2::new(tile_x, inner.center().y - TILE / 2.0),
        Vec2::splat(TILE),
    );
    paint_tile(ui.painter(), tile, art, false, ui.visuals().dark_mode);
    // The text between the tile and the controls, one line each.
    let text_left = inner.left() + TILE + ROW_GAP / 1.5;
    let text_width = (inner.right() - controls_width - ROW_GAP - text_left).max(40.0);
    let one_line = |text: &str, font: FontId, color: Color32| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
        ui.painter().layout_job(job)
    };
    let title_g = one_line(title, TextStyle::Body.resolve(ui.style()), p.text);
    let sub_g = one_line(
        subtitle,
        TextStyle::Small.resolve(ui.style()),
        subtitle_color,
    );
    let text_h = title_g.size().y + 2.0 + sub_g.size().y;
    let text_rect = Rect::from_x_y_ranges(
        text_left..=text_left + text_width,
        inner.center().y - text_h / 2.0..=inner.center().y + text_h / 2.0,
    );
    let x = |w: f32| dir::mirror_x(inner, text_left, w);
    let title_h = title_g.size().y;
    ui.painter().galley(
        Pos2::new(x(title_g.size().x), text_rect.top()),
        title_g,
        p.text,
    );
    ui.painter().galley(
        Pos2::new(x(sub_g.size().x), text_rect.top() + title_h + 2.0),
        sub_g,
        subtitle_color,
    );
    let hover_rect = Rect::from_x_y_ranges(
        dir::mirror_x(inner, text_left, text_width)
            ..=dir::mirror_x(inner, text_left, text_width) + text_width,
        rect.y_range(),
    );
    let response = ui.interact(hover_rect, id.with("text"), Sense::hover());
    // The controls at the end edge, as wide as they were last frame.
    let cx = dir::mirror_x(inner, inner.right() - controls_width, controls_width);
    let slot = Rect::from_x_y_ranges(cx..=cx + controls_width, inner.y_range());
    let mut end = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(slot)
            .layout(dir::leading(egui::Align::Center)),
    );
    let used = end.horizontal(controls).response.rect.width();
    if (used - controls_width).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, used));
        ui.ctx().request_repaint();
    }
    response
}

/// A boxed-list row whose controls need the whole width, such as a list of
/// chips: the title on top and the controls under it.
pub fn pref_block(ui: &mut egui::Ui, title: &str, content: impl FnOnce(&mut egui::Ui)) {
    let p = theme::palette(ui);
    let first = ui.min_rect().height() < 1.0;
    let pad = ROW_PAD as i8;
    let frame = egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(pad, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            dir::vertical(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.label(egui::RichText::new(title).color(p.text));
                content(ui);
            });
        });
    if !first {
        row_divider(ui, frame.response.rect);
    }
}

/// A numbered step marker: the number in a circle, or a check once the step is
/// complete. A step that has to wait for an earlier one (`ready` is false) is
/// gray, so the accent marks only the step to do now.
pub fn step_badge(ui: &mut egui::Ui, number: usize, done: bool, ready: bool) -> Response {
    let p = theme::palette(ui);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(STEP_BADGE), Sense::hover());
    if ui.is_rect_visible(rect) {
        let t = animate(ui, response.id.with("done"), done, MOTION * 2.0);
        let r = animate(ui, response.id.with("ready"), ready || done, MOTION * 2.0);
        let fill = mix(mix(p.control_pressed, p.accent, r), p.success, t);
        let ink = mix(p.text_weak, p.on_accent, r.max(t));
        let painter = ui.painter();
        painter.circle_filled(rect.center(), STEP_BADGE / 2.0, fill);
        let number = number.to_string();
        let (text, font) = if t > 0.5 {
            (crate::icons::CHECK, FontId::proportional(16.0))
        } else {
            (number.as_str(), FontId::proportional(14.5))
        };
        painter.text(rect.center(), Align2::CENTER_CENTER, text, font, ink);
    }
    response
}
