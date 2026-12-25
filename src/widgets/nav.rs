//! The sidebar's list, and pages that slide over each other.
use super::*;

/// A full-width sidebar row like GNOME Settings': a symbolic icon and its
/// label, on a soft neutral highlight when hovered. The selected row's
/// highlight comes from the [`nav_list`] around it, so it can glide.
pub fn nav_item(
    ui: &mut egui::Ui,
    art: Option<Art>,
    text: &str,
    selected: bool,
    dimmed: bool,
    badge: Option<usize>,
) -> Response {
    let p = theme::palette(ui);
    let font = TextStyle::Body.resolve(ui.style());
    let color = if dimmed { p.text_weak } else { p.text };
    let height = if art.is_some() { 40.0 } else { 32.0 };
    let width = ui.available_width();
    let reserved =
        12.0 + if art.is_some() { 30.0 } else { 0.0 } + if badge.is_some() { 44.0 } else { 12.0 };
    // In the narrow icon rail only the icon shows, centered; the name is the tooltip.
    let rail = art.is_some() && width < 80.0;
    let galley = elided(ui, text, font, color, (width - reserved).max(1.0), 1);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    response.widget_info(|| WidgetInfo::selected(egui::Role::Tab, true, selected, text));
    if ui.is_rect_visible(rect) {
        let id = response.id;
        let hover = animate(ui, id.with("hover"), response.hovered(), MOTION);
        let press = animate(
            ui,
            id.with("press"),
            response.is_pointer_button_down_on(),
            MOTION * 0.5,
        );
        // Adwaita's sidebar: 6 % ink on hover, more while pressed.
        let alpha = if selected { 0.0 } else { 0.06 * hover } + 0.08 * press;
        let painter = ui.painter();
        painter.rect_filled(
            rect,
            CornerRadius::same(RADIUS),
            ink(ui).gamma_multiply(alpha),
        );
        if response.has_focus() {
            painter.rect_stroke(
                rect,
                CornerRadius::same(RADIUS),
                Stroke::new(FOCUS_RING, p.accent.gamma_multiply(0.5)),
                StrokeKind::Inside,
            );
        }
        // Laid out left to right, then mirrored for right-to-left languages.
        let mut x = rect.left() + 12.0;
        if rail && let Some(art) = art {
            let glyph =
                painter.layout_no_wrap(art.glyph.to_owned(), crate::icons::fill(19.0), color);
            painter.galley_with_override_text_color(
                rect.center() - glyph.size() / 2.0,
                glyph,
                color,
            );
            return response.on_hover_text(text);
        }
        if let Some(art) = art {
            let glyph =
                painter.layout_no_wrap(art.glyph.to_owned(), crate::icons::fill(17.0), color);
            painter.galley_with_override_text_color(
                Pos2::new(
                    dir::mirror_x(rect, x + (18.0 - glyph.size().x) / 2.0, glyph.size().x),
                    rect.center().y - glyph.size().y / 2.0,
                ),
                glyph,
                color,
            );
            x += 18.0 + 12.0;
        }
        painter.galley_with_override_text_color(
            Pos2::new(
                dir::mirror_x(rect, x, galley.size().x),
                rect.center().y - galley.size().y / 2.0,
            ),
            galley,
            color,
        );
        if let Some(count) = badge {
            let label = ui.painter().layout_no_wrap(
                count.to_string(),
                FontId::proportional(11.5),
                p.text_weak,
            );
            let pill = Rect::from_center_size(
                rect.right_center() - Vec2::new(10.0 + label.size().x / 2.0 + 6.0, 0.0),
                Vec2::new((label.size().x + 12.0).max(20.0), 20.0),
            );
            let pill = pill.translate(Vec2::new(
                dir::mirror_x(rect, pill.min.x, pill.width()) - pill.min.x,
                0.0,
            ));
            painter.rect_filled(pill, CornerRadius::same(255), p.control);
            painter.galley_with_override_text_color(
                pill.center() - label.size() / 2.0,
                label,
                p.text_weak,
            );
        }
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// The color Adwaita tints rows with: near-black, or white in dark mode.
pub(super) fn ink(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::WHITE
    } else {
        Color32::from_rgb(0, 0, 6)
    }
}

/// The hairline between two rows of a list, along the top of the second.
pub(super) fn row_divider(ui: &egui::Ui, row: Rect) {
    let line = Stroke::new(1.0, ink(ui).gamma_multiply(0.08));
    ui.painter().hline(row.x_range(), row.top(), line);
}

/// A list of [`nav_item`]s whose selection highlight glides from the old
/// row to the new one. `content` adds the rows and returns the selected
/// row's index and rect, if a row is selected.
pub fn nav_list(
    ui: &mut egui::Ui,
    id_salt: &str,
    content: impl FnOnce(&mut egui::Ui) -> Option<(usize, Rect)>,
) {
    let id = Id::unique(("nav_list", id_salt));
    // Kept relative to the list, so scrolling it moves the highlight along.
    let origin = ui.cursor().min.to_vec2();
    let highlight = ui.painter().add(egui::Shape::Noop);
    let selected = content(ui);
    let now = ui.input(|i| i.time);
    let shown = animate(ui, id.with("shown"), selected.is_some(), MOTION);
    // The row it glides to, where it started from, and when.
    let state: Option<(usize, Rect, Rect, f64)> = ui.data(|d| d.get_temp(id));
    let (to, from, start) = match (state, selected) {
        (Some((index, _, from, start)), Some((i, rect))) if index == i => {
            (rect.translate(-origin), from, start)
        }
        (Some((_, to, from, start)), Some((i, rect))) => {
            // Glide on from wherever the highlight is now.
            let t = glide(ui, now, start);
            let here = lerp_rect(from, to, t);
            let to = rect.translate(-origin);
            ui.data_mut(|d| d.insert_temp(id, (i, to, here, now)));
            (to, here, now)
        }
        (None, Some((i, rect))) => {
            let to = rect.translate(-origin);
            ui.data_mut(|d| d.insert_temp(id, (i, to, to, now)));
            (to, to, now)
        }
        // Nothing selected: the highlight fades where it was.
        (Some((_, to, from, start)), None) => (to, from, start),
        (None, None) => return,
    };
    let t = glide(ui, now, start);
    if t < 1.0 {
        ui.ctx().request_repaint();
    }
    let rect = lerp_rect(from, to, t).translate(origin);
    ui.painter().set(
        highlight,
        egui::epaint::RectShape::filled(
            rect,
            CornerRadius::same(RADIUS),
            ink(ui).gamma_multiply(0.1 * shown),
        ),
    );
}

/// How far a [`nav_list`] highlight has glided, eased, from 0 to 1.
pub(super) fn glide(ui: &egui::Ui, now: f64, start: f64) -> f32 {
    if ui.style().animation_time == 0.0 {
        return 1.0;
    }
    let t = ((now - start) as f32 / (MOTION * 1.25)).clamp(0.0, 1.0);
    emath::easing::cubic_out(t)
}

pub(super) fn lerp_rect(from: Rect, to: Rect, t: f32) -> Rect {
    Rect::from_min_max(from.min.lerp(to.min, t), from.max.lerp(to.max, t))
}

/// Lays out one line of text, ending in "…" if it doesn't fit.
pub(super) fn elided(
    ui: &egui::Ui,
    text: &str,
    font: FontId,
    color: Color32,
    max_width: f32,
    max_rows: usize,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat::simple(font, color),
    );
    job.wrap = egui::text::TextWrapping {
        max_width: max_width.max(20.0),
        max_rows,
        break_anywhere: max_rows == 1,
        overflow_character: Some('…'),
    };
    ui.painter().layout_job(job)
}

/// How far the page underneath drifts while another slides over it, as a
/// share of the width.
pub(super) const PAGE_PARALLAX: f32 = 0.25;
/// How dark the page underneath gets once fully covered.
pub(super) const PAGE_DIM: f32 = 0.12;
/// How far a page at the same depth rises or sinks into place, in points.
pub(super) const PAGE_RISE: f32 = 28.0;

/// Shows the page at `depth`, animated like libadwaita's navigation view:
/// going deeper slides the new page in from the end edge over the old one,
/// which drifts back and dims under its shadow; going back slides the top page
/// away again. A new `key` at the same depth fades in while it rises into
/// place from below, or sinks from above when its `order` (its place in the
/// sidebar) comes before the old page's, following the sidebar's highlight.
/// `page` draws the page at the depth it is given, so both can show during
/// a slide.
pub fn navigation(
    ui: &mut egui::Ui,
    id_salt: &str,
    depth: u8,
    order: usize,
    key: impl std::hash::Hash + std::fmt::Debug,
    mut page: impl FnMut(&mut egui::Ui, u8),
) {
    let id = Id::unique(("navigation", id_salt));
    let key = Id::unique(key);
    let now = ui.input(|i| i.time);
    // The shown page and its depth and order, when it arrived, the depth it
    // came from, and which way it rises (1 up, -1 down).
    let state: Option<(Id, u8, usize, f64, u8, f32)> = ui.data(|d| d.get_temp(id));
    let (start, from, rise) = match state {
        Some((k, d, _, start, from, rise)) if k == key && d == depth => (start, from, rise),
        Some((_, old_depth, old_order, ..)) => {
            let rise = f32::from(order.cmp(&old_order) as i8);
            ui.data_mut(|d| d.insert_temp(id, (key, depth, order, now, old_depth, rise)));
            (now, old_depth, rise)
        }
        // The first page shows as it is.
        None => {
            let first = (key, depth, order, f64::MIN, depth, 0.0_f32);
            ui.data_mut(|d| d.insert_temp(id, first));
            (f64::MIN, depth, 0.0)
        }
    };
    let sliding = from != depth;
    let duration = if sliding {
        theme::SLIDE_MOTION
    } else {
        theme::PAGE_MOTION
    };
    let elapsed = ((now - start) as f32 / duration).clamp(0.0, 1.0);
    let rect = ui.available_rect_before_wrap();
    let clip = ui.clip_rect().intersect(rect);
    let layout = *ui.layout();
    // Each depth keeps its own ids, so scroll positions survive a slide.
    let mut show = |ui: &mut egui::Ui, depth: u8, offset: Vec2, opacity: f32| {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("page", depth))
                .max_rect(rect.translate(offset))
                .layout(layout),
        );
        child.set_clip_rect(clip);
        child.multiply_opacity(opacity);
        page(&mut child, depth);
    };
    if elapsed >= 1.0 || ui.style().animation_time == 0.0 {
        show(ui, depth, Vec2::ZERO, 1.0);
    } else {
        ui.ctx().request_repaint();
        // A slide starts fast and settles gently, the way a spring does.
        let eased = if sliding {
            emath::easing::exponential_out(elapsed)
        } else {
            emath::easing::cubic_out(elapsed)
        };
        if !sliding {
            let dy = rise * PAGE_RISE * (1.0 - eased);
            show(ui, depth, Vec2::new(0.0, dy), eased);
        } else {
            // How far the deeper page covers the other: 0 to 1 going in, 1 to 0 going back.
            let covered = if depth > from { eased } else { 1.0 - eased };
            let toward_end = if dir::is_rtl() { -1.0 } else { 1.0 };
            let width = clip.width();
            show(
                ui,
                depth.min(from),
                Vec2::new(-toward_end * PAGE_PARALLAX * width * covered, 0.0),
                1.0,
            );
            let painter = ui.painter().with_clip_rect(clip);
            painter.rect_filled(
                clip,
                CornerRadius::ZERO,
                Color32::BLACK.gamma_multiply(PAGE_DIM * covered),
            );
            let dx = toward_end * width * (1.0 - covered);
            let top = clip.translate(Vec2::new(dx, 0.0));
            let shadow = egui::Shadow {
                offset: [0, 0],
                blur: 24,
                spread: 0,
                color: Color32::from_black_alpha(50),
            };
            painter.add(shadow.as_shape(top, CornerRadius::ZERO));
            painter.rect_filled(top, CornerRadius::ZERO, ui.visuals().panel_fill);
            show(ui, depth.max(from), Vec2::new(dx, 0.0), 1.0);
            // Nothing takes clicks until the page has settled.
            ui.interact(clip, id.with("settling"), Sense::click_and_drag());
        }
    }
    ui.advance_cursor_after_rect(rect);
}
