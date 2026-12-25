//! Drop areas, empty lists and sections that open and close.
use super::*;

/// A large click-or-drop target for adding files. It glows while the pointer is
/// over it or files are being dragged over the window.
pub fn drop_zone(
    ui: &mut egui::Ui,
    icon: &str,
    title: &str,
    subtitle: &str,
    detail: &str,
    files_hovering: bool,
    height: f32,
) -> Response {
    let p = theme::palette(ui);
    let size = Vec2::new(ui.available_width(), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, title));
    if ui.is_rect_visible(rect) {
        let hover = animate(
            ui,
            response.id.with("hover"),
            response.hovered() || files_hovering,
            MOTION,
        );
        let painter = ui.painter();
        // At rest a quiet dashed outline, the usual sign of a drop target;
        // the accent comes in only while it can take something.
        painter.rect_filled(
            rect,
            CornerRadius::same(12),
            mix(p.sunken, p.accent, hover * 0.08),
        );
        let outline = rounded_outline(rect.shrink(1.0), 12.0);
        if hover > 0.5 {
            painter.add(egui::Shape::closed_line(
                outline,
                Stroke::new(2.0, mix(p.border, p.accent, hover)),
            ));
        } else {
            painter.extend(egui::Shape::dashed_line(
                &outline,
                Stroke::new(1.5, mix(ink(ui).gamma_multiply(0.28), p.accent, hover)),
                7.0,
                5.0,
            ));
        }
        let c = rect.center();
        let lift = -3.0 * hover;
        painter.circle_filled(
            c + Vec2::new(0.0, -34.0 + lift),
            28.0,
            p.accent.gamma_multiply(0.14 + hover * 0.1),
        );
        painter.text(
            c + Vec2::new(0.0, -34.0 + lift),
            Align2::CENTER_CENTER,
            icon,
            FontId::proportional(28.0),
            p.accent,
        );
        painter.text(
            c + Vec2::new(0.0, 12.0),
            Align2::CENTER_CENTER,
            title,
            FontId::proportional(17.0),
            p.text,
        );
        painter.text(
            c + Vec2::new(0.0, 34.0),
            Align2::CENTER_CENTER,
            subtitle,
            FontId::proportional(13.5),
            p.text_weak,
        );
        if !detail.is_empty() {
            let galley = elided(
                ui,
                detail,
                FontId::proportional(12.0),
                p.text_weak,
                rect.width() - 40.0,
                1,
            );
            painter.galley(
                c + Vec2::new(-galley.size().x / 2.0, 52.0),
                galley,
                p.text_weak,
            );
        }
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// The points around a rounded rectangle, closed back to the first one.
pub(super) fn rounded_outline(rect: Rect, radius: f32) -> Vec<Pos2> {
    let r = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    let corners = [
        (Pos2::new(rect.right() - r, rect.top() + r), -90.0_f32),
        (Pos2::new(rect.right() - r, rect.bottom() - r), 0.0),
        (Pos2::new(rect.left() + r, rect.bottom() - r), 90.0),
        (Pos2::new(rect.left() + r, rect.top() + r), 180.0),
    ];
    let mut points = Vec::with_capacity(4 * 9 + 1);
    for (center, start) in corners {
        for i in 0..=8 {
            let a = (start + 90.0 * i as f32 / 8.0).to_radians();
            points.push(center + Vec2::new(a.cos(), a.sin()) * r);
        }
    }
    points.push(points[0]);
    points
}

/// A centered icon with a message, for empty lists.
pub fn empty_state(ui: &mut egui::Ui, icon: &str, text: &str, height: f32) {
    let p = theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let painter = ui.painter();
    painter.text(
        rect.center() - Vec2::new(0.0, 12.0),
        Align2::CENTER_CENTER,
        icon,
        FontId::proportional(30.0),
        p.text_weak.gamma_multiply(0.7),
    );
    painter.text(
        rect.center() + Vec2::new(0.0, 18.0),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(14.0),
        p.text_weak,
    );
}

/// Paints a sleek, modern chevron that rotates smoothly from pointing right (0°) to pointing
/// down (90°). In right-to-left languages it points left when closed.
pub fn paint_chevron(
    painter: &egui::Painter,
    center: Pos2,
    size: f32,
    openness: f32,
    stroke: Stroke,
) {
    let flip = if dir::is_rtl() { -1.0 } else { 1.0 };
    let angle = openness * (std::f32::consts::PI * 0.5);
    let cos = angle.cos();
    let sin = angle.sin();
    let rotate =
        |x: f32, y: f32| -> Vec2 { Vec2::new(flip * (x * cos - y * sin), x * sin + y * cos) };
    let half_w = size * 0.35;
    let half_h = size * 0.6;
    let p1 = center + rotate(-half_w, -half_h);
    let apex = center + rotate(half_w, 0.0);
    let p2 = center + rotate(-half_w, half_h);
    painter.line_segment([p1, apex], stroke);
    painter.line_segment([apex, p2], stroke);
}

/// A modern collapsible section card with a sleek rotating chevron, clean hover states,
/// and border framing to replace archaic disclosure triangles and vertical tree lines.
pub fn collapsible_section<R>(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    icon: Option<&str>,
    title: &str,
    badge: Option<&str>,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<R> {
    let p = theme::palette(ui);
    let id = ui.make_persistent_id(id_salt);
    let mut state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, {
            #[cfg(debug_assertions)]
            let open = crate::devshot::expand_sections();
            #[cfg(not(debug_assertions))]
            let open = false;
            open
        });
    let is_open = state.is_open();
    let openness = state.openness(ui.ctx());

    // Like libadwaita's expander row, without a card: a header row under a
    // hairline and, when open, the content's rows, split by hairlines too.
    let line = Stroke::new(1.0, ink(ui).gamma_multiply(0.08));
    let result = egui::Frame::new()
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            let header_height = 46.0;
            let (header_rect, response) = ui.allocate_exact_size(
                Vec2::new(ui.available_width(), header_height),
                Sense::click(),
            );
            ui.painter()
                .hline(header_rect.x_range(), header_rect.top(), line);
            response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, title));
            if response.clicked() {
                state.set_open(!is_open);
            }
            if ui.is_rect_visible(header_rect) {
                let hover = animate(ui, id.with("hover"), response.hovered(), MOTION);
                let painter = ui.painter();
                painter.rect_filled(
                    header_rect.shrink2(Vec2::new(0.0, 1.0)),
                    CornerRadius::same(RADIUS),
                    p.control_hover.gamma_multiply(hover * 0.6),
                );
                paint_section_header(
                    painter,
                    header_rect,
                    &p,
                    icon,
                    title,
                    badge,
                    openness,
                    hover,
                );
            }
            let response = response.on_hover_cursor(CursorIcon::PointingHand);
            let _ = response;
            state.show_body_unindented(ui, |ui| {
                let top = ui.cursor().top();
                let width = ui.available_rect_before_wrap().x_range();
                ui.painter().hline(width, top, line);
                dir::vertical(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    content(ui)
                })
                .inner
            })
        })
        .inner;
    state.store(ui.ctx());
    result.map(|res| res.inner)
}

/// A section header's chevron, icon and title from the start edge, and its
/// badge at the end edge.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_section_header(
    painter: &egui::Painter,
    rect: Rect,
    p: &Palette,
    icon: Option<&str>,
    title: &str,
    badge: Option<&str>,
    openness: f32,
    hover: f32,
) {
    let mirror = |x: f32, w: f32| dir::mirror_x(rect, x, w);
    let chevron_center = Pos2::new(mirror(rect.min.x + 22.0, 0.0), rect.center().y);
    let chevron_color = mix(p.text_weak, p.accent, hover.max(openness));
    paint_chevron(
        painter,
        chevron_center,
        9.0,
        openness,
        Stroke::new(2.0, chevron_color),
    );
    let mut text_x = rect.min.x + 40.0;
    if let Some(ic) = icon {
        let icon_galley =
            painter.layout_no_wrap(ic.to_owned(), FontId::proportional(15.0), p.accent);
        painter.galley(
            Pos2::new(
                mirror(text_x, icon_galley.size().x),
                rect.center().y - icon_galley.size().y / 2.0,
            ),
            icon_galley,
            p.accent,
        );
        text_x += 22.0;
    }
    let title_galley = painter.layout_no_wrap(title.to_owned(), FontId::proportional(14.5), p.text);
    painter.galley(
        Pos2::new(
            mirror(text_x, title_galley.size().x),
            rect.center().y - title_galley.size().y / 2.0,
        ),
        title_galley,
        p.text,
    );
    if let Some(b) = badge {
        let badge_font = FontId::proportional(12.0);
        let badge_galley = painter.layout_no_wrap(b.to_owned(), badge_font, p.accent);
        let badge_size = badge_galley.size() + Vec2::new(12.0, 4.0);
        let badge_rect = Rect::from_min_size(
            Pos2::new(
                mirror(rect.max.x - badge_size.x - 14.0, badge_size.x),
                rect.center().y - badge_size.y / 2.0,
            ),
            badge_size,
        );
        painter.rect_filled(
            badge_rect,
            CornerRadius::same(255),
            p.accent.gamma_multiply(0.15),
        );
        painter.galley(
            badge_rect.center() - badge_galley.size() / 2.0,
            badge_galley,
            p.accent,
        );
    }
}
