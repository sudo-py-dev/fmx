//! Tool cards, art tiles and the cards behind them.
use super::*;

/// Fill and glyph colors for a tile in the current theme.
pub(super) fn tile_colors(art: Art, solid: bool, dark: bool) -> (Color32, Color32) {
    if solid {
        (art.hue, Color32::WHITE)
    } else if dark {
        (
            art.hue.gamma_multiply(0.22),
            mix(art.hue, Color32::WHITE, 0.3),
        )
    } else {
        (
            art.hue.gamma_multiply(0.14),
            mix(art.hue, Color32::BLACK, 0.12),
        )
    }
}

/// Paints a rounded tile with a filled icon into `rect`.
pub fn paint_tile(painter: &egui::Painter, rect: Rect, art: Art, solid: bool, dark: bool) {
    let (fill, fg) = tile_colors(art, solid, dark);
    let radius = (rect.height() * 0.28).round().clamp(4.0, 14.0) as u8;
    painter.rect_filled(rect, CornerRadius::same(radius), fill);
    if solid {
        // A soft top highlight gives the solid tile some depth.
        let top = Rect::from_min_max(rect.min, Pos2::new(rect.max.x, rect.center().y));
        painter.rect_filled(
            top,
            CornerRadius {
                nw: radius,
                ne: radius,
                sw: 0,
                se: 0,
            },
            Color32::from_white_alpha(22),
        );
    }
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        art.glyph,
        crate::icons::fill(rect.height() * 0.58),
        fg,
    );
}

/// A standalone icon tile.
pub fn icon_tile(ui: &mut egui::Ui, art: Art, size: f32, solid: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if ui.is_rect_visible(rect) {
        paint_tile(ui.painter(), rect, art, solid, ui.visuals().dark_mode);
    }
    response
}

/// The soft shadow under a libadwaita card; dark cards are lit instead.
pub fn card_shadow(dark: bool) -> egui::Shadow {
    egui::Shadow {
        offset: [0, 1],
        blur: if dark { 0 } else { 4 },
        spread: 0,
        color: Color32::from_black_alpha(if dark { 0 } else { 20 }),
    }
}

/// The hairline around a card.
pub fn card_stroke(p: &Palette, dark: bool) -> Stroke {
    let ink = if dark {
        Color32::from_white_alpha(10)
    } else {
        Color32::from_black_alpha(14)
    };
    let _ = p;
    Stroke::new(1.0, ink)
}

/// Paints an empty card into `rect`.
pub fn paint_card(painter: &egui::Painter, rect: Rect, p: &Palette, dark: bool) {
    let radius = CornerRadius::same(theme::CARD_RADIUS);
    painter.add(card_shadow(dark).as_shape(rect, radius));
    painter.rect(
        rect,
        radius,
        p.surface,
        card_stroke(p, dark),
        StrokeKind::Inside,
    );
}

/// A tool card's smallest size; cards grow to fill the row evenly.
pub const CARD_SIZE: Vec2 = Vec2::new(198.0, 76.0);
/// The space between two cards. A card leaves 6 of its own height free, so the
/// rows end up as far apart as the columns.
pub const CARD_GAP: Vec2 = Vec2::new(18.0, 12.0);
/// The widest a tool card grows.
pub const CARD_MAX_WIDTH: f32 = 254.0;

/// The width of each card in a grid filling the row.
pub fn card_width(ui: &egui::Ui) -> f32 {
    let gap = CARD_GAP.x;
    let available = ui.available_width();
    let columns = ((available + gap) / (CARD_SIZE.x + gap)).floor().max(1.0);
    ((available - gap * (columns - 1.0)) / columns)
        .min(CARD_MAX_WIDTH)
        .floor()
}

/// Reserve space before entering a card's ID scope. In a wrapping row, a bare
/// scope would paint at the current cursor before the parent can wrap it.
pub fn tool_card_cell<R>(
    ui: &mut egui::Ui,
    width: f32,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    let layout = (*ui.layout()).with_main_wrap(false);
    ui.allocate_ui_with_layout(Vec2::new(width, CARD_SIZE.y), layout, content)
}

/// A tool card for the tool grid, flat like a libadwaita card: hovering and
/// pressing only darken it a little.
pub fn tool_card(
    ui: &mut egui::Ui,
    width: f32,
    art: Art,
    title: &str,
    subtitle: &str,
    unavailable: bool,
) -> Response {
    let p = theme::palette(ui);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, CARD_SIZE.y), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, title));
    if ui.is_rect_visible(rect) {
        let hover = animate(ui, response.id.with("hover"), response.hovered(), MOTION);
        let press = animate(
            ui,
            response.id.with("press"),
            response.is_pointer_button_down_on(),
            MOTION * 0.5,
        );
        // Full width, so cards line up with the headings above them.
        let card = rect.shrink2(Vec2::new(0.0, 3.0));
        let painter = ui.painter();
        paint_card(painter, card, &p, ui.visuals().dark_mode);
        let ink = ink(ui);
        painter.rect_filled(
            card,
            CornerRadius::same(theme::CARD_RADIUS),
            ink.gamma_multiply(0.03 * hover + 0.05 * press),
        );
        if response.has_focus() {
            painter.rect_stroke(
                card,
                CornerRadius::same(theme::CARD_RADIUS),
                Stroke::new(FOCUS_RING, p.accent.gamma_multiply(0.5)),
                StrokeKind::Inside,
            );
        }
        let opacity = if unavailable { DISABLED_OPACITY } else { 1.0 };
        // The icon sits at the start, the name (and a weak subtitle) beside it.
        const PAD: f32 = 12.0;
        const TILE: f32 = 34.0;
        const GAP: f32 = 10.0;
        let tile_x = dir::mirror_x(card, card.min.x + PAD, TILE);
        let tile = Rect::from_min_size(
            Pos2::new(tile_x, card.center().y - TILE / 2.0),
            Vec2::splat(TILE),
        );
        let dimmed = Art {
            hue: art.hue.gamma_multiply(opacity),
            ..art
        };
        paint_tile(painter, tile, dimmed, true, ui.visuals().dark_mode);
        let text_left = card.min.x + PAD + TILE + GAP;
        // The ⋮ button sits in the trailing corner (see `tool_cards`), so the
        // text stops short of it instead of running underneath.
        const MENU_ROOM: f32 = 34.0;
        let text_width = card.width() - PAD - TILE - GAP - MENU_ROOM;
        let title_g = elided(
            ui,
            title,
            FontId::proportional(14.5),
            p.text,
            text_width,
            if subtitle.is_empty() { 2 } else { 1 },
        );
        let sub = (!subtitle.is_empty()).then(|| {
            elided(
                ui,
                subtitle,
                FontId::proportional(12.0),
                p.text_weak,
                text_width,
                1,
            )
        });
        let block = title_g.size().y + sub.as_ref().map_or(0.0, |g| 2.0 + g.size().y);
        let top = card.center().y - block / 2.0;
        let title_x = dir::mirror_x(card, text_left, title_g.size().x);
        let title_h = title_g.size().y;
        painter.galley(Pos2::new(title_x, top), title_g, p.text);
        if let Some(sub) = sub {
            let sub_x = dir::mirror_x(card, text_left, sub.size().x);
            painter.galley(Pos2::new(sub_x, top + title_h + 2.0), sub, p.text_weak);
        }
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}
