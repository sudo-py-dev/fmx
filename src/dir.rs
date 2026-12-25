//! Layout direction: mirrors the UI for right-to-left languages.
//!
//! egui lays everything out left to right. These helpers make the UI follow
//! the active language instead:
//! - [`vertical`] and [`column`] align content to the start edge. egui then
//!   also flows every `ui.horizontal` inside them from that edge;
//! - [`leading`] and [`trailing`] replace `Layout::left_to_right` and
//!   `Layout::right_to_left` for rows that start at the start or end edge;
//! - widgets that paint themselves ask [`is_rtl`] where icons and fills go.
//!
//! Text order inside a string is handled by the epaint of the egui fork;
//! this module only places widgets.

use eframe::egui::{self, Align, InnerResponse, Layout, Response, Sense, Ui, UiBuilder};

/// Whether the UI is mirrored for a right-to-left language.
pub fn is_rtl() -> bool {
    crate::i18n::is_rtl()
}

/// The edge text starts from: left, or right in right-to-left languages.
pub fn start() -> Align {
    if is_rtl() { Align::Max } else { Align::Min }
}

/// A top-down layout aligned to the start edge.
pub fn column() -> Layout {
    Layout::top_down(start())
}

/// A row that flows from the start edge.
pub fn leading(valign: Align) -> Layout {
    if is_rtl() {
        Layout::right_to_left(valign)
    } else {
        Layout::left_to_right(valign)
    }
}

/// A row that flows from the end edge, for content pinned to the end.
pub fn trailing(valign: Align) -> Layout {
    if is_rtl() {
        Layout::left_to_right(valign)
    } else {
        Layout::right_to_left(valign)
    }
}

/// Puts `add` (about `width` wide) at the end edge of the current row when it
/// fits there, and otherwise just next in the row, so in a wrapping row it
/// moves to the next line instead of overlapping what came before.
pub fn at_end<R>(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let room = room_left(ui);
    if room >= width + ui.spacing().item_spacing.x {
        ui.with_layout(trailing(Align::Center), add).inner
    } else {
        add(ui)
    }
}

/// The width left on the current row, from the cursor to the row's far edge.
/// `available_width` counts the whole row in a wrapping layout, so it can't
/// tell how much fits beside what is already on the row.
pub fn room_left(ui: &Ui) -> f32 {
    let (cursor, row) = (ui.cursor(), ui.max_rect());
    let room = if ui.layout().main_dir() == egui::Direction::RightToLeft {
        cursor.max.x - row.min.x
    } else {
        row.max.x - cursor.min.x
    };
    room.max(0.0)
}

/// Like `ui.vertical`, aligned to the start edge.
pub fn vertical<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
    ui.scope_builder(UiBuilder::new().layout(column()), add_contents)
}

/// The contents of a drop-down menu: full-width items with text on the
/// start edge. egui's own menus always align their text to the left.
pub fn menu<R>(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    // While egui measures a new menu, right-aligned items would sit at the far
    // end of all the room it could take, making the menu that wide; measured
    // from the left, it fits its items.
    let align = if ui.is_sizing_pass() {
        Align::Min
    } else {
        start()
    };
    ui.with_layout(Layout::top_down_justified(align), add_contents)
        .inner
}

/// A side panel on the start edge.
pub fn start_panel(id: &'static str) -> egui::Panel {
    if is_rtl() {
        egui::Panel::right(id)
    } else {
        egui::Panel::left(id)
    }
}

/// A checkbox with its box on the start edge. egui always puts the box on
/// the left, so right-to-left languages get a box followed by a clickable label.
pub fn checkbox(ui: &mut Ui, checked: &mut bool, text: &str) -> Response {
    if !is_rtl() {
        return ui.checkbox(checked, text);
    }
    ui.with_layout(leading(Align::Center), |ui| {
        // The box's own padding is the gap, as in egui's checkbox with text.
        ui.spacing_mut().item_spacing.x = 0.0;
        let mut response = ui.add(egui::Checkbox::without_text(checked));
        let label = ui.add(egui::Label::new(text).sense(Sense::click()));
        if label.clicked() {
            *checked = !*checked;
            response.mark_changed();
        }
        response | label
    })
    .inner
}

/// Where something `width` wide starts inside `rect`, given where it would
/// start (`x`) in a left-to-right layout: mirrored in right-to-left languages.
pub fn mirror_x(rect: egui::Rect, x: f32, width: f32) -> f32 {
    if is_rtl() {
        rect.max.x - (x - rect.min.x) - width
    } else {
        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lays out `text` with FMX's fonts and returns its rows as `(char, x)` in
    /// logical order.
    fn layout(text: &str, wrap_width: f32) -> Vec<Vec<(char, f32)>> {
        layout_in(&context(), text, wrap_width)
    }

    fn context() -> egui::Context {
        let ctx = egui::Context::default();
        crate::icons::install(&ctx);
        // Fonts load on the first frame; the frame's texture uploads are not needed.
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        ctx
    }

    fn layout_in(ctx: &egui::Context, text: &str, wrap_width: f32) -> Vec<Vec<(char, f32)>> {
        let galley = ctx.fonts_mut(|fonts| {
            fonts.layout(
                text.to_owned(),
                egui::FontId::proportional(14.0),
                egui::Color32::WHITE,
                wrap_width,
            )
        });
        galley
            .rows
            .iter()
            .map(|row| row.row.glyphs.iter().map(|g| (g.chr, g.pos.x)).collect())
            .collect()
    }

    #[test]
    fn bidi_caret_tracks_logical_text_and_clicks() {
        let ctx = egui::Context::default();
        crate::icons::install(&ctx);
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        for text in ["שלום", "שלום MP4", "MP4 שלום", "search"] {
            let galley = ctx.fonts_mut(|fonts| {
                fonts.layout(
                    text.to_owned(),
                    egui::FontId::proportional(14.0),
                    egui::Color32::WHITE,
                    f32::INFINITY,
                )
            });
            let row = &galley.rows[0];
            let n = text.chars().count();
            let end = row.x_offset(egui::epaint::text::CharIndex(n));
            let last = row.glyphs.last().unwrap();
            let expected = if text == "search" {
                row.size.x
            } else if text.ends_with('ם') {
                last.pos.x
            } else {
                last.pos.x + last.advance_width
            };
            assert!((end - expected).abs() < 0.01, "{text}: {end} != {expected}");
            // At the exact boundary of a left-to-right paragraph that ends in a
            // right-to-left run the fork resolves the click by caret affinity,
            // so that single end position is not required to round-trip.
            let last_checked = if text == "MP4 שלום" { n - 1 } else { n };
            for i in 0..=last_checked {
                let x = row.x_offset(egui::epaint::text::CharIndex(i));
                let hit = row.char_at(x);
                assert!((row.x_offset(hit) - x).abs() < 0.01, "{text}: {i}");
            }
            if text == "שלום" {
                assert!(row.x_offset(egui::epaint::text::CharIndex(0)) > end);
                assert_eq!(row.char_at(-100.0).0, n);
                assert_eq!(row.char_at(1000.0).0, 0);
            }
        }
    }

    #[test]
    fn bidi_caret_uses_paragraph_direction_on_wrapped_latin_row() {
        let ctx = egui::Context::default();
        crate::icons::install(&ctx);
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        let galley = ctx.fonts_mut(|fonts| {
            fonts.layout(
                "שלום hello world!".to_owned(),
                egui::FontId::proportional(14.0),
                egui::Color32::WHITE,
                90.0,
            )
        });
        // The last row holds only Latin text: no right-to-left glyph of its own.
        let row = galley.rows.last().unwrap();
        let text: String = row.glyphs.iter().map(|g| g.chr).collect();
        assert_eq!(text, "world!");
        // The closing `!` takes the paragraph's right-to-left direction, so
        // the row's logical end is that glyph's left edge.
        let bang = row.glyphs.last().unwrap();
        let end = row.x_offset(egui::epaint::text::CharIndex(row.glyphs.len()));
        assert!((end - bang.pos.x).abs() < 0.01, "{end} != {}", bang.pos.x);
    }

    fn x_of(row: &[(char, f32)], c: char) -> f32 {
        row.iter().find(|(g, _)| *g == c).expect("char in row").1
    }

    /// The row's characters from left to right, as they appear on screen.
    fn visual(row: &[(char, f32)]) -> String {
        let mut sorted = row.to_vec();
        sorted.sort_by(|a, b| a.1.total_cmp(&b.1));
        sorted.into_iter().map(|(c, _)| c).collect()
    }

    #[test]
    fn hebrew_reads_right_to_left() {
        let rows = layout("שלום עולם", f32::INFINITY);
        assert_eq!(visual(&rows[0]), "םלוע םולש");
    }

    #[test]
    fn wrapped_hebrew_keeps_its_line_order() {
        let rows = layout("שלום עולם", 40.0);
        assert_eq!(rows.len(), 2);
        assert!(visual(&rows[0]).contains("םולש"), "{rows:?}");
        assert!(visual(&rows[1]).contains("םלוע"), "{rows:?}");
    }

    #[test]
    fn latin_inside_hebrew_stays_left_to_right() {
        let rows = layout("המרה ל-MP4", f32::INFINITY);
        assert_eq!(visual(&rows[0]), "MP4-ל הרמה");
    }

    #[test]
    fn brackets_mirror_in_hebrew() {
        let rows = layout("(שלום)", f32::INFINITY);
        // Glyphs keep their typed character; the fork mirrors the bracket's
        // shape when drawing, so the logical "(" (rightmost) is drawn as ")"'s
        // mirror image. The Hebrew screens were checked by screenshot.
        assert_eq!(visual(&rows[0]), ")םולש(");
    }

    #[test]
    fn direction_mark_makes_latin_start_read_right_to_left() {
        // Without the mark the first letter, M, makes the line left to right.
        let rows = layout("MP4 קובץ", f32::INFINITY);
        assert!(x_of(&rows[0], 'M') < x_of(&rows[0], 'ק'), "{rows:?}");
        // With it, the line is right to left, so MP4 comes first: on the right.
        let rows = layout("\u{200F}MP4 קובץ", f32::INFINITY);
        assert!(x_of(&rows[0], 'M') > x_of(&rows[0], 'ק'), "{rows:?}");
        assert!(x_of(&rows[0], 'ק') > x_of(&rows[0], 'ץ'), "{rows:?}");
    }

    /// Numbers and what follows them that swapped places: "MB 20" for "20 MB".
    fn swapped_numbers(ctx: &egui::Context, text: &str) -> Vec<String> {
        let row: Vec<(char, f32)> = layout_in(ctx, text, f32::INFINITY)
            .concat()
            .into_iter()
            .filter(|(c, _)| !('\u{2066}'..='\u{2069}').contains(c))
            .collect();
        let is_unit = |c: char| c == '×' || c.is_ascii_alphabetic();
        let mut swapped = Vec::new();
        for (i, &(c, x)) in row.iter().enumerate() {
            let space = usize::from(row.get(i + 1).is_some_and(|(c, _)| *c == ' '));
            let Some(&(next, next_x)) = row.get(i + 1 + space) else {
                continue;
            };
            let measure =
                (c.is_ascii_digit() && is_unit(next)) || (c == '×' && next.is_ascii_digit());
            if measure && next_x < x {
                swapped.push(row[i..=i + 1 + space].iter().map(|(c, _)| c).collect());
            }
        }
        swapped
    }

    #[test]
    fn numbers_keep_their_units_in_right_to_left_languages() {
        let ctx = context();
        let mut wrong = Vec::new();
        for (language, text) in [
            ("he", include_str!("../locales/he.json")),
            ("ar", include_str!("../locales/ar.json")),
        ] {
            for (key, text) in crate::i18n::parse(text, true) {
                // Any number will do for the ones filled in later.
                let mut filled = String::new();
                for part in text.split('{') {
                    let rest = part.split_once('}').map_or(part, |(_, rest)| rest);
                    filled += if rest.len() == part.len() { "" } else { "640" };
                    filled += rest;
                }
                for swap in swapped_numbers(&ctx, &filled) {
                    wrong.push(format!("{language} {key}: {swap}"));
                }
            }
        }
        let size = crate::i18n::isolate("3.1 MB");
        for sentence in ["\u{200F}{} מתוך {}", "\u{200F}{} · {} · נותרו 0:08"] {
            let text = sentence.replace("{}", &size);
            wrong.extend(swapped_numbers(&ctx, &text));
            // The parts still follow each other from right to left.
            let row = layout_in(&ctx, &text, f32::INFINITY).concat();
            let at: Vec<f32> = row
                .iter()
                .filter(|(c, _)| *c == '3')
                .map(|(_, x)| *x)
                .collect();
            assert!(at[0] > at[1], "{text}");
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Glyphs off the pixel grid look heavier than their neighbours.
    #[test]
    fn mixed_text_stays_on_the_pixel_grid() {
        let rows = layout(
            "\u{200F}ספרים (EPUB, FB2) ל-PDF או TXT - מובנה",
            f32::INFINITY,
        );
        for (c, x) in &rows[0] {
            assert!((x - x.round()).abs() < 1e-3, "{c:?} at {x}");
        }
    }

    #[test]
    fn english_is_untouched() {
        let rows = layout("Convert to MP4 (fast)", f32::INFINITY);
        let xs: Vec<f32> = rows[0].iter().map(|(_, x)| *x).collect();
        assert!(xs.windows(2).all(|w| w[0] <= w[1]), "{xs:?}");
        assert_eq!(visual(&rows[0]), "Convert to MP4 (fast)");
    }

    #[test]
    fn rtl_strings_start_with_the_direction_mark() {
        let he = crate::i18n::parse(r#"{"a": "שלום", "b": "PDF → TXT"}"#, true);
        assert!(he["a"].starts_with(crate::i18n::RTL_MARK));
        assert!(he["b"].contains(crate::icons::ARROW_LEFT));
        let en = crate::i18n::parse(r#"{"b": "PDF → TXT"}"#, false);
        assert!(en["b"].contains(crate::icons::ARROW_RIGHT));
    }

    // ---- Checks added with the egui fork: editing, Arabic, mixed text. ----

    fn key(key: egui::Key, shift: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers {
                shift,
                ..Default::default()
            },
        }
    }

    /// Runs one frame with a focused single-line editor over `text`, feeding it
    /// `events`; returns the editor's rect, the cursor range, and copied text.
    fn edit_frame(
        ctx: &egui::Context,
        text: &mut String,
        events: Vec<egui::Event>,
    ) -> (egui::Rect, Option<(usize, usize)>, String) {
        let mut rect = egui::Rect::NOTHING;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 100.0),
            )),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let edit = egui::TextEdit::singleline(text)
                .id(egui::Id::NULL.with("fork_edit"))
                .desired_width(300.0);
            let response = ui.add(edit);
            ui.memory_mut(|m| m.request_focus(response.id));
            rect = response.rect;
        });
        out.textures_delta.clear();
        let range = egui::TextEdit::load_state(ctx, egui::Id::NULL.with("fork_edit"))
            .and_then(|s| s.cursor.char_range())
            .map(|r| (r.primary.index.0, r.secondary.index.0));
        let copied = out.platform_output.commands.iter().find_map(|c| match c {
            egui::OutputCommand::CopyText(t) => Some(t.clone()),
            _ => None,
        });
        (rect, range, copied.unwrap_or_default())
    }

    #[test]
    fn editing_mixed_hebrew_and_english_keeps_logical_order() {
        let ctx = egui::Context::default();
        crate::icons::install(&ctx);
        let mut text = String::from("שלום MP4 עולם");
        edit_frame(&ctx, &mut text, vec![]);
        edit_frame(&ctx, &mut text, vec![key(egui::Key::End, false)]);
        let (_, range, _) = edit_frame(&ctx, &mut text, vec![]);
        assert_eq!(range, Some((13, 13)));
        // The paragraph is right to left, so the left arrow moves forward in the
        // text (already at the end) and the right arrow moves back one character.
        let (_, range, _) = edit_frame(&ctx, &mut text, vec![key(egui::Key::ArrowLeft, false)]);
        assert_eq!(range, Some((13, 13)));
        let (_, range, _) = edit_frame(&ctx, &mut text, vec![key(egui::Key::ArrowRight, false)]);
        assert_eq!(range, Some((12, 12)));
        // Shift+arrow extends a selection; copy returns it in typing order.
        edit_frame(&ctx, &mut text, vec![key(egui::Key::ArrowRight, true)]);
        let (_, range, _) = edit_frame(&ctx, &mut text, vec![key(egui::Key::ArrowRight, true)]);
        assert_eq!(range, Some((10, 12)));
        let (_, _, copied) = edit_frame(&ctx, &mut text, vec![egui::Event::Copy]);
        assert_eq!(copied, "ול");
        // Paste replaces the selection and the text stays in typing order.
        edit_frame(&ctx, &mut text, vec![egui::Event::Paste("abc".into())]);
        assert_eq!(text, "שלום MP4 עabcם");
    }

    #[test]
    fn mouse_click_in_hebrew_text_places_the_caret_at_the_nearest_boundary() {
        let ctx = egui::Context::default();
        crate::icons::install(&ctx);
        let mut text = String::from("שלום");
        let (rect, _, _) = edit_frame(&ctx, &mut text, vec![]);
        let y = rect.center().y;
        // Hebrew starts at the right edge: a click near the start edge puts
        // the caret before the first letter, one past the end edge after the last.
        let click = |x: f32| {
            vec![
                egui::Event::PointerMoved(egui::pos2(x, y)),
                egui::Event::PointerButton {
                    pos: egui::pos2(x, y),
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
                egui::Event::PointerButton {
                    pos: egui::pos2(x, y),
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                },
            ]
        };
        let mut t = text.clone();
        let (_, range, _) = edit_frame(&ctx, &mut t, click(rect.left() + 1.0));
        assert_eq!(range, Some((4, 4)), "left edge is the end of Hebrew text");
    }

    fn noto_naskh() -> Option<Vec<u8>> {
        std::fs::read("/usr/share/fonts/truetype/noto/NotoNaskhArabic-Regular.ttf")
            .or_else(|_| std::fs::read("/usr/share/fonts/truetype/noto/NotoNaskhArabic-Bold.ttf"))
            .ok()
    }

    fn arabic_width(ctx: &egui::Context, text: &str) -> f32 {
        ctx.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(
                    text.to_owned(),
                    egui::FontId::new(20.0, egui::FontFamily::Name("arabic_fixture".into())),
                    egui::Color32::WHITE,
                )
                .size()
                .x
        })
    }

    /// Dev fixture: uses a system Arabic font when present (not shipped).
    #[test]
    fn arabic_letters_join_with_an_arabic_font() {
        let Some(bytes) = noto_naskh() else {
            eprintln!("skipped: no system Noto Naskh Arabic");
            return;
        };
        let ctx = egui::Context::default();
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert(
            "naskh".into(),
            std::sync::Arc::new(egui::FontData::from_owned(bytes)),
        );
        fonts.families.insert(
            egui::FontFamily::Name("arabic_fixture".into()),
            vec!["naskh".into()],
        );
        ctx.set_fonts(fonts);
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        // Three joined beh letters are far narrower than three isolated ones.
        let joined = arabic_width(&ctx, "ببب");
        let isolated = arabic_width(&ctx, "ب") * 3.0;
        assert!(
            joined < isolated * 0.8,
            "joined {joined} vs isolated {isolated}"
        );
    }
}
