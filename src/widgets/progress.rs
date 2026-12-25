//! Progress bars and small status marks.
use super::*;

/// A rounded, tinted pill with an icon and short text.
pub fn chip(ui: &mut egui::Ui, icon: &str, text: &str, color: Color32) -> Response {
    let font = TextStyle::Small.resolve(ui.style());
    let galley = ui.painter().layout_no_wrap(
        format!("{}{icon} {text}", crate::i18n::direction_mark()),
        FontId::new(font.size + 0.5, font.family),
        color,
    );
    let size = galley.size() + Vec2::new(16.0, 8.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(255), color.gamma_multiply(0.16));
        ui.painter()
            .galley(rect.center() - galley.size() / 2.0, galley, color);
    }
    response
}

/// Height of a progress bar.
pub(super) const PROGRESS_HEIGHT: f32 = 20.0;

/// A progress bar whose value glides toward its target instead of jumping.
/// It fills from the start edge (the right in right-to-left languages).
pub fn progress(ui: &mut egui::Ui, id: Id, target: f32, text: String, width: f32) -> Response {
    let time = if ui.style().animation_time == 0.0 {
        0.0
    } else {
        VALUE_MOTION
    };
    let shown = ui
        .ctx()
        .animate_value_with_time(id, target.clamp(0.0, 1.0), time);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, PROGRESS_HEIGHT), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(egui::Role::ProgressIndicator, true, &text));
    if ui.is_rect_visible(rect) && shown > 0.0 {
        // At least a circle, so a little progress still shows.
        let filled = (rect.width() * shown).max(rect.height());
        let x = dir::mirror_x(rect, rect.min.x, filled);
        let fill = Rect::from_min_size(Pos2::new(x, rect.min.y), Vec2::new(filled, rect.height()));
        paint_bar(ui, rect, Some(fill), text);
    } else if ui.is_rect_visible(rect) {
        paint_bar(ui, rect, None, text);
    }
    response
}

/// A bar for work whose progress is unknown: a short segment slides along it.
/// With reduced motion it stays still in the middle.
pub fn busy(ui: &mut egui::Ui, text: &str, width: f32) -> Response {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, PROGRESS_HEIGHT), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(egui::Role::ProgressIndicator, true, text));
    if ui.is_rect_visible(rect) {
        let segment = rect.width() * 0.3;
        let travel = rect.width() - segment;
        let place = if ui.style().animation_time == 0.0 {
            0.5
        } else {
            ui.ctx().request_repaint();
            // Back and forth once every two seconds, easing at the ends.
            let t = (ui.input(|i| i.time) * std::f64::consts::PI).sin() as f32;
            0.5 + 0.5 * t
        };
        let fill = Rect::from_min_size(
            Pos2::new(rect.min.x + travel * place, rect.min.y),
            Vec2::new(segment, rect.height()),
        );
        paint_bar(ui, rect, Some(fill), text.to_owned());
    }
    response
}

/// A rounded track with `fill` on it and `text` in the middle, in two colors
/// (one over the track, one over the fill), so it reads wherever the fill is.
pub(super) fn paint_bar(ui: &egui::Ui, rect: Rect, fill: Option<Rect>, text: String) {
    let p = theme::palette(ui);
    let painter = ui.painter().with_clip_rect(rect);
    let round = CornerRadius::same(255);
    // The controls' color: it stands out on plain and striped rows alike.
    painter.rect_filled(rect, round, p.control);
    let galley = painter.layout_no_wrap(
        text,
        TextStyle::Small.resolve(ui.style()),
        Color32::PLACEHOLDER,
    );
    let pos = rect.center() - galley.size() / 2.0;
    // Text in the track's color, then the fill over it, then the fill's part
    // of the text again in the color that reads on the fill.
    painter.galley_with_override_text_color(pos, galley.clone(), p.text);
    if let Some(fill) = fill {
        painter.rect_filled(fill, round, p.accent);
        painter
            .with_clip_rect(fill.intersect(rect))
            .galley_with_override_text_color(pos, galley, p.on_accent);
    }
}

/// Size of a flag in the language picker.
pub const FLAG_SIZE: Vec2 = Vec2::new(22.0, 15.0);

/// The flag artwork: `assets/flags/<code>.svg` is the source, the PNG next to
/// it is that SVG rendered at 3x, so flags look the same on every system
/// (flag emoji are missing on Windows) without an SVG renderer in the app.
pub(super) const FLAGS: [(&str, &[u8]); 7] = [
    ("ar", include_bytes!("../../assets/flags/ar.png")),
    ("de", include_bytes!("../../assets/flags/de.png")),
    ("en", include_bytes!("../../assets/flags/en.png")),
    ("es", include_bytes!("../../assets/flags/es.png")),
    ("fr", include_bytes!("../../assets/flags/fr.png")),
    ("he", include_bytes!("../../assets/flags/he.png")),
    ("ru", include_bytes!("../../assets/flags/ru.png")),
];

/// Draws the flag of a UI language inside `rect`, with a hairline border.
/// Unknown codes get a neutral tile.
pub fn paint_flag(ui: &egui::Ui, rect: Rect, code: &str) {
    let ctx = ui.ctx();
    let id = egui::Id::NULL.with(("flag_texture", code));
    let texture = ctx.data_mut(|d| d.get_temp::<egui::TextureHandle>(id));
    let texture = texture.or_else(|| {
        let bytes = FLAGS.iter().find(|(c, _)| *c == code)?.1;
        let image = image::load_from_memory(bytes).ok()?.to_rgba8();
        let size = [image.width() as usize, image.height() as usize];
        let pixels = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
        let handle = ctx.load_texture(format!("flag-{code}"), pixels, egui::TextureOptions::LINEAR);
        ctx.data_mut(|d| d.insert_temp(id, handle.clone()));
        Some(handle)
    });
    let painter = ui.painter();
    match texture {
        Some(texture) => {
            painter.image(
                texture.id(),
                rect,
                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => {
            painter.rect_filled(rect, 0.0, Color32::from_rgb(130, 140, 160));
        }
    }
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, Color32::from_black_alpha(60)),
        egui::StrokeKind::Inside,
    );
}
