//! Buttons, and the ⋮ button on cards.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The main action of a view: filled with the accent color.
    Primary,
    /// Ordinary actions.
    Secondary,
    /// Low-emphasis actions in dense places such as table rows.
    Ghost,
    /// Destructive or stopping actions.
    Danger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    /// The one main action of a screen.
    Large,
    Regular,
    Small,
}

/// Fill and text colors for (rest, hover, pressed).
pub(super) fn colors(kind: Kind, p: &Palette) -> ([Color32; 3], Color32, Option<Color32>) {
    match kind {
        Kind::Primary => (
            [p.accent, p.accent_hover, p.accent_pressed],
            p.on_accent,
            None,
        ),
        Kind::Secondary => (
            [p.control, p.control_hover, p.control_pressed],
            p.text,
            None,
        ),
        Kind::Ghost => (
            [Color32::TRANSPARENT, p.control_hover, p.control_pressed],
            p.text,
            None,
        ),
        Kind::Danger => (
            [
                p.control,
                p.danger.gamma_multiply(0.18),
                p.danger.gamma_multiply(0.3),
            ],
            p.danger,
            None,
        ),
    }
}

/// A standard button with an optional leading icon.
pub fn button(
    ui: &mut egui::Ui,
    icon: Option<&str>,
    text: &str,
    kind: Kind,
    size: Size,
) -> Response {
    button_tinted(ui, icon, None, text, kind, size)
}

/// An icon action with one translated name for assistive tools and its tooltip.
pub fn icon_button(
    ui: &mut egui::Ui,
    icon: &str,
    label: impl AsRef<str>,
    kind: Kind,
    size: Size,
) -> Response {
    let label = label.as_ref();
    let response = button(ui, Some(icon), "", kind, size);
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    response.on_hover_text(label)
}

/// The small round "clear" button drawn inside a text field at `rect`. It
/// takes no room in the layout and has no frame: a weak × that gains a soft
/// round highlight on hover, and a thin accent ring only for keyboard focus.
pub fn field_clear_button(ui: &mut egui::Ui, rect: Rect, label: &str) -> Response {
    let p = theme::palette(ui);
    let response = ui
        .interact(rect, ui.next_auto_id().with("field_clear"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, label));
    let painter = ui.painter_at(rect);
    let center = rect.center();
    let radius = rect.width().min(rect.height()) / 2.0;
    if response.is_pointer_button_down_on() {
        painter.circle_filled(center, radius, p.control_pressed);
    } else if response.hovered() {
        painter.circle_filled(center, radius, p.control_hover);
    }
    if response.has_focus() && !response.hovered() {
        painter.circle_stroke(center, radius - 1.0, Stroke::new(1.5, p.accent));
    }
    let color = if response.hovered() {
        p.text
    } else {
        p.text_weak
    };
    let arm = radius * 0.38;
    let stroke = Stroke::new(1.5, color);
    painter.line_segment(
        [center + Vec2::new(-arm, -arm), center + Vec2::new(arm, arm)],
        stroke,
    );
    painter.line_segment(
        [center + Vec2::new(arm, -arm), center + Vec2::new(-arm, arm)],
        stroke,
    );
    response.on_hover_text(label)
}

/// Whether a card's ⋮ button is drawn: always while it is open or has keyboard
/// focus, otherwise only while the pointer is over its card.
pub fn actions_visible(pointer_over_card: bool, focused: bool, open: bool) -> bool {
    pointer_over_card || focused || open
}

/// The round ⋮ button that opens an item's menu. Only the dots show at rest;
/// a round fill appears on hover and stays pressed while its menu is open. The
/// dots are drawn, so they are crisper than the font glyph. With `card`, the
/// dots show only while the pointer is over that card, the button has focus or
/// its menu is open; the button keeps its place and stays keyboard reachable.
pub fn actions_button(ui: &mut egui::Ui, label: &str, card: Option<Rect>) -> Response {
    let p = theme::palette(ui);
    let side = 28.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    if ui.is_rect_visible(rect) {
        let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response));
        let shown = card.is_none_or(|c| {
            actions_visible(ui.rect_contains_pointer(c), response.has_focus(), open)
        });
        let show = animate(ui, response.id.with("show"), shown, MOTION);
        let id = response.id;
        let hover = animate(ui, id.with("hover"), response.hovered(), MOTION);
        let press = animate(
            ui,
            id.with("press"),
            open || response.is_pointer_button_down_on(),
            MOTION * 0.5,
        );
        // No circle at rest: it fades in on hover and darkens while pressed.
        let fill = mix(
            mix(Color32::TRANSPARENT, p.control_hover, hover),
            p.control_pressed,
            press,
        );
        let painter = ui.painter().with_clip_rect(ui.clip_rect());
        let center = rect.center();
        painter.circle_filled(center, side / 2.0, fill);
        if response.has_focus() {
            painter.circle_stroke(
                center,
                side / 2.0 + FOCUS_RING,
                Stroke::new(FOCUS_RING, p.accent.gamma_multiply(0.5)),
            );
        }
        let color = p.text.gamma_multiply(show);
        for dy in [-5.0, 0.0, 5.0] {
            painter.circle_filled(center + Vec2::new(0.0, dy), 1.8, color);
        }
    }
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(label)
}

/// A small icon action with an inset highlight and the full click target.
pub fn compact_icon_button(ui: &mut egui::Ui, icon: &str, label: &str) -> Response {
    let response = button_tinted_inset(ui, Some(icon), None, "", Kind::Ghost, Size::Small, 4.0);
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    response.on_hover_text(label)
}

/// A button's laid-out icon and text, and its size.
pub(super) struct ButtonContent {
    pub(super) icon: Option<std::sync::Arc<egui::Galley>>,
    pub(super) text: Option<std::sync::Arc<egui::Galley>>,
    pub(super) gap: f32,
    pub(super) content_w: f32,
    pub(super) size: Vec2,
}

pub(super) fn button_content(
    ui: &egui::Ui,
    icon: Option<&str>,
    text: &str,
    size: Size,
    color: Color32,
) -> ButtonContent {
    let base = TextStyle::Button.resolve(ui.style());
    let font = match size {
        Size::Small => FontId::new(base.size - 1.5, base.family.clone()),
        Size::Large => FontId::new(base.size + 1.0, base.family.clone()),
        Size::Regular => base,
    };
    let icon_galley = icon.map(|i| {
        ui.painter().layout_no_wrap(
            i.to_owned(),
            FontId::new(font.size + 1.5, font.family.clone()),
            color,
        )
    });
    let text_galley =
        (!text.is_empty()).then(|| ui.painter().layout_no_wrap(text.to_owned(), font, color));
    let gap = if icon_galley.is_some() && text_galley.is_some() {
        ICON_GAP
    } else {
        0.0
    };
    let content_w = icon_galley.as_ref().map_or(0.0, |g| g.size().x)
        + gap
        + text_galley.as_ref().map_or(0.0, |g| g.size().x);
    let (height, pad) = match size {
        Size::Small => (SMALL_BUTTON_HEIGHT, 9.0),
        Size::Regular => (BUTTON_HEIGHT, 14.0),
        Size::Large => (LARGE_BUTTON_HEIGHT, 22.0),
    };
    ButtonContent {
        icon: icon_galley,
        text: text_galley,
        gap,
        content_w,
        size: Vec2::new((content_w + pad * 2.0).max(height), height),
    }
}

/// How wide [`button`] draws this icon and text, to lay out around it beforehand.
pub fn button_width(ui: &egui::Ui, icon: Option<&str>, text: &str, size: Size) -> f32 {
    button_content(ui, icon, text, size, Color32::PLACEHOLDER)
        .size
        .x
}

/// Like [`button`], with the icon drawn in its own color.
pub fn button_tinted(
    ui: &mut egui::Ui,
    icon: Option<&str>,
    tint: Option<Color32>,
    text: &str,
    kind: Kind,
    size: Size,
) -> Response {
    button_tinted_inset(ui, icon, tint, text, kind, size, 0.0)
}

pub(super) fn button_tinted_inset(
    ui: &mut egui::Ui,
    icon: Option<&str>,
    tint: Option<Color32>,
    text: &str,
    kind: Kind,
    size: Size,
    inset: f32,
) -> Response {
    // Disabled through `ui.add_enabled_ui`, like egui's own widgets.
    let enabled = ui.is_enabled();
    let p = theme::palette(ui);
    let (fills, text_color, border) = colors(kind, &p);
    let ButtonContent {
        icon: icon_galley,
        text: text_galley,
        gap,
        content_w,
        size: button_size,
    } = button_content(ui, icon, text, size, text_color);
    let (width, height) = (button_size.x, button_size.y);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), sense);
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, enabled, text));

    if ui.is_rect_visible(rect) {
        let id = response.id;
        let hover = animate(ui, id.with("hover"), enabled && response.hovered(), MOTION);
        let press = animate(
            ui,
            id.with("press"),
            enabled && response.is_pointer_button_down_on(),
            MOTION * 0.5,
        );
        let mut fill = mix(mix(fills[0], fills[1], hover), fills[2], press);
        // A disabled button turns plain gray with readable text, rather than a
        // washed-out color that looks broken and is hard to read.
        let disabled_flat = !enabled && kind != Kind::Ghost;
        if disabled_flat {
            fill = p.control;
        }
        let text_color = if disabled_flat {
            p.text_weak
        } else {
            text_color
        };
        let tint = if disabled_flat { None } else { tint };
        let opacity = if enabled || disabled_flat {
            1.0
        } else {
            DISABLED_OPACITY
        };
        let painter = ui.painter().with_clip_rect(ui.clip_rect());
        let stroke = border.map_or(Stroke::NONE, |c| {
            Stroke::new(1.0, c.gamma_multiply(opacity))
        });
        painter.rect(
            rect.shrink(inset),
            CornerRadius::same(RADIUS),
            fill.gamma_multiply(opacity),
            stroke,
            StrokeKind::Inside,
        );
        if response.has_focus() {
            painter.rect_stroke(
                rect.expand(FOCUS_RING),
                CornerRadius::same(RADIUS + 2),
                Stroke::new(FOCUS_RING, p.accent.gamma_multiply(0.5)),
                StrokeKind::Outside,
            );
        }
        // The icon leads: left of the text, or right of it in right-to-left languages.
        let content = Rect::from_center_size(rect.center(), Vec2::new(content_w, 0.0));
        let mut x = content.min.x;
        if let Some(g) = icon_galley {
            let color = tint.filter(|_| kind != Kind::Primary).unwrap_or(text_color);
            let w = g.size().x;
            painter.galley_with_override_text_color(
                Pos2::new(
                    dir::mirror_x(content, x, w),
                    rect.center().y - g.size().y / 2.0,
                ),
                g,
                color.gamma_multiply(opacity),
            );
            x += w + gap;
        }
        if let Some(g) = text_galley {
            let w = g.size().x;
            painter.galley_with_override_text_color(
                Pos2::new(
                    dir::mirror_x(content, x, w),
                    rect.center().y - g.size().y / 2.0,
                ),
                g,
                text_color.gamma_multiply(opacity),
            );
        }
    }
    if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}
