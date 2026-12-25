//! Building blocks of settings: groups, rows and drop-downs.
use super::*;

/// A [`widgets::pref_row`] that opens `url` in the browser when clicked,
/// with the "opens outside" arrow on its end edge.
pub(super) fn link_row(ui: &mut egui::Ui, title: &str, subtitle: &str, url: &str) {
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
pub(super) fn group_title(ui: &mut egui::Ui, title: &str) {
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
pub(super) fn line_rows(ui: &mut egui::Ui, rows: impl FnOnce(&mut egui::Ui)) {
    dir::vertical(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        rows(ui);
    });
}

/// Space between preferences groups, as on libadwaita's preferences pages.
pub(super) const GROUP_GAP: f32 = 12.0;

/// A libadwaita preferences group: an optional title and description,
/// then one card of [`widgets::pref_row`]s split by hairlines.
pub(super) fn pref_group(
    ui: &mut egui::Ui,
    heading: Option<(&str, &str)>,
    rows: impl FnOnce(&mut egui::Ui),
) {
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

/// Lays out `content` at most `max_width` wide, centered in the available space.
pub(super) fn centered(ui: &mut egui::Ui, max_width: f32, content: impl FnOnce(&mut egui::Ui)) {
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

/// A libadwaita card: white (lit in dark mode), rounded, softly shadowed.
pub(super) fn card_frame(ui: &egui::Ui) -> egui::Frame {
    let p = theme::palette(ui);
    let dark = ui.visuals().dark_mode;
    egui::Frame::new()
        .fill(p.surface)
        .stroke(widgets::card_stroke(&p, dark))
        .shadow(widgets::card_shadow(dark))
        .corner_radius(CornerRadius::same(theme::CARD_RADIUS))
}

/// A rounded surface that groups related controls.
pub(super) fn card(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    card_frame(ui)
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui);
        });
}

/// One labelled row of a two-column options grid.
/// One option of a tool: a GNOME boxed-list row with its controls at the
/// end. Rows go inside a [`pref_group`].
pub(super) fn row(ui: &mut egui::Ui, label: &str, content: impl FnOnce(&mut egui::Ui)) {
    widgets::pref_row(ui, label, "", content);
}

/// A grid row with a short explanation under the control.
/// An on/off option: a [`row`] ending in a switch, as in GNOME.
pub(super) fn switch_row(ui: &mut egui::Ui, label: &str, on: &mut bool) {
    row(ui, label, |ui| {
        widgets::switch(ui, on);
    });
}

/// A [`row`] with a line of explanation under its title.
pub(super) fn row_hint(
    ui: &mut egui::Ui,
    label: &str,
    hint: &str,
    content: impl FnOnce(&mut egui::Ui),
) {
    widgets::pref_row(ui, label, hint, content);
}

/// A checkbox that enables a numeric field; unchecked means `None`.
pub(super) fn optional_number(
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

pub(super) fn combo<T: PartialEq + Clone>(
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
