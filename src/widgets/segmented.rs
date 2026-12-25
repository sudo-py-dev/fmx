//! A row of choices, one of which is on.
use super::*;

/// A row of joined choices where exactly one is selected: radio buttons that
/// read as one control, drawn like libadwaita's toggle group with a raised
/// pill that slides to the chosen item. Returns `true` when the selection changed.
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    value: &mut T,
    choices: &[(T, &str)],
) -> bool {
    let p = theme::palette(ui);
    let dark = ui.visuals().dark_mode;
    let font = TextStyle::Button.resolve(ui.style());
    let mut changed = false;
    let group_id = ui.next_auto_id();
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.horizontal(|ui| {
            // The track goes under the items, so reserve its place first.
            let track = ui.painter().add(egui::Shape::Noop);
            let pill = ui.painter().add(egui::Shape::Noop);
            ui.add_space(SEGMENT_INSET);
            let mut outer = Rect::NOTHING;
            let mut chosen = None;
            for (choice, text) in choices {
                let selected = *value == *choice;
                let galley = ui
                    .painter()
                    .layout_no_wrap((*text).to_owned(), font.clone(), p.text);
                let size = Vec2::new(
                    galley.size().x + SEGMENT_PAD * 2.0,
                    SEGMENT_HEIGHT + SEGMENT_INSET * 2.0,
                );
                let (cell, response) = ui.allocate_exact_size(size, Sense::click());
                outer = outer.union(cell);
                let rect = cell.shrink2(Vec2::new(0.0, SEGMENT_INSET));
                response.widget_info(|| {
                    WidgetInfo::selected(egui::Role::RadioButton, true, selected, *text)
                });
                if response.clicked() && !selected {
                    *value = *choice;
                    changed = true;
                }
                if *value == *choice {
                    chosen = Some(rect);
                }
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let hover = animate(ui, response.id.with("hover"), response.hovered(), MOTION);
                let painter = ui.painter();
                if hover > 0.0 && *value != *choice {
                    painter.rect_filled(
                        rect.shrink(1.0),
                        CornerRadius::same(RADIUS - 1),
                        p.control_hover.gamma_multiply(hover),
                    );
                }
                if response.has_focus() {
                    painter.rect_stroke(
                        rect,
                        CornerRadius::same(RADIUS - 1),
                        Stroke::new(FOCUS_RING, p.accent.gamma_multiply(0.5)),
                        StrokeKind::Inside,
                    );
                }
                painter.galley_with_override_text_color(
                    rect.center() - galley.size() / 2.0,
                    galley,
                    p.text,
                );
                response.on_hover_cursor(CursorIcon::PointingHand);
            }
            ui.add_space(SEGMENT_INSET);
            let outer = outer.expand2(Vec2::new(SEGMENT_INSET, 0.0));
            ui.painter().set(
                track,
                egui::epaint::RectShape::filled(outer, CornerRadius::same(RADIUS + 2), p.control),
            );
            if let Some(target) = chosen {
                let time = if ui.style().animation_time == 0.0 {
                    0.0
                } else {
                    MOTION
                };
                let ctx = ui.ctx();
                let left = ctx.animate_value_with_time(group_id.with("l"), target.left(), time);
                let right = ctx.animate_value_with_time(group_id.with("r"), target.right(), time);
                let rect = Rect::from_x_y_ranges(left..=right, target.y_range());
                let raised = if dark { p.control_pressed } else { p.surface };
                let radius = CornerRadius::same(RADIUS);
                ui.painter().set(
                    pill,
                    egui::Shape::Vec(vec![
                        egui::Shadow {
                            offset: [0, 1],
                            blur: 3,
                            spread: 0,
                            color: Color32::from_black_alpha(if dark { 60 } else { 30 }),
                        }
                        .as_shape(rect, radius)
                        .into(),
                        egui::epaint::RectShape::filled(rect, radius, raised).into(),
                    ]),
                );
            }
        });
    });
    changed
}
