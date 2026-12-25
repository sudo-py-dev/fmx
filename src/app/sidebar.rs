//! The sidebar: categories, search and Settings.
use super::*;

/// Reserve the clear action before laying out the editor, including on the
/// frame that receives the first character. TextEdit's width includes its frame.
pub(super) fn tool_search(ui: &mut egui::Ui, text: &mut String) -> (egui::Response, bool) {
    let p = theme::palette(ui);
    // The field takes the sidebar's full width; its clear button sits inside
    // it at the end edge, and only while there is something to clear.
    const CLEAR: f32 = 22.0;
    let clear_room = (CLEAR + 10.0) as i8;
    let margin = if dir::is_rtl() {
        Margin {
            left: clear_room,
            right: 10,
            top: 7,
            bottom: 7,
        }
    } else {
        Margin {
            left: 10,
            right: clear_room,
            top: 7,
            bottom: 7,
        }
    };
    let width = ui.available_width().max(0.0);
    let search = ui.add_sized(
        egui::vec2(width, theme::BUTTON_HEIGHT),
        TextEdit::singleline(text)
            .id(Id::unique("tool_search"))
            .hint_text(icons::label(icons::MAGNIFYING_GLASS, tr("grid.search")))
            .align(egui::Align2([dir::start(), Align::Center]))
            .background_color(p.surface)
            .margin(margin)
            .desired_width(0.0),
    );
    let mut clear = false;
    if !text.is_empty() {
        let field = search.rect;
        let x = dir::mirror_x(field, field.right() - 5.0 - CLEAR, CLEAR);
        let button = egui::Rect::from_min_size(
            egui::pos2(x, field.center().y - CLEAR / 2.0),
            egui::Vec2::splat(CLEAR),
        );
        clear = widgets::field_clear_button(ui, button, tr("action.clear")).clicked();
    }
    (search, clear)
}

/// The app's icon and name, at the top of the sidebar or header bar.
pub(super) fn app_title(ui: &mut egui::Ui) {
    widgets::icon_tile(ui, art::LOGO, 26.0, true);
    ui.label(RichText::new(tr("app.name")).size(16.0).strong());
}

impl FmxApp {
    /// The Settings button in the sidebar's header, like the menu button in
    /// GNOME Settings, with a dot when an update is waiting there.
    pub(super) fn settings_button(&mut self, ui: &mut egui::Ui) {
        let news = self.update_news();
        let settings = widgets::icon_button(
            ui,
            icons::GEAR,
            tr("action.settings"),
            Kind::Ghost,
            Size::Regular,
        );
        if news {
            // A dot on the button's top end corner: an update is waiting in Settings.
            let r = settings.rect;
            let x = dir::mirror_x(r, r.max.x - 9.0, 0.0);
            let p = theme::palette(ui);
            ui.painter()
                .circle_filled(egui::pos2(x, r.min.y + 7.0), 4.0, p.accent);
        }
        if settings
            .on_hover_text_at_pointer(if news {
                tr("update.available_hint")
            } else {
                tr("action.settings")
            })
            .clicked()
        {
            self.show_settings = !self.show_settings;
            if news {
                self.settings_tab = SettingsTab::Updates;
            }
        }
    }

    pub(super) fn sidebar(&mut self, ui: &mut egui::Ui, rail: bool) {
        if rail {
            ui.vertical_centered(|ui| {
                widgets::icon_tile(ui, art::LOGO, 26.0, true);
                ui.add_space(6.0);
                self.settings_button(ui);
            });
            ui.add_space(10.0);
            self.sidebar_lists(ui);
            return;
        }
        ui.horizontal(|ui| {
            ui.set_min_height(HEADER_HEIGHT);
            app_title(ui);
            ui.with_layout(dir::trailing(Align::Center), |ui| {
                self.settings_button(ui);
            });
        });
        ui.add_space(10.0);
        // Searching shows the matching tools from every category, and leaves
        // an open tool to show them.
        let (search, mut clear_search) = tool_search(ui, &mut self.search);
        let search = search.on_hover_text(ui.ctx().format_shortcut(&FIND_TOOLS));
        if search.changed() {
            self.reset_tool_scroll = true;
        }
        clear_search |= search.has_focus() && ui.input(|input| input.key_pressed(Key::Escape));
        if clear_search {
            self.search.clear();
            search.request_focus();
        }
        if search.changed() && !self.search.trim().is_empty() {
            self.in_editor = false;
        }
        ui.add_space(10.0);
        self.sidebar_lists(ui);
    }

    /// Favorites and the category list, full width or as icons in the rail.
    pub(super) fn sidebar_lists(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical()
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                if !self.settings.favorite_tools.is_empty() || !self.settings.presets.is_empty() {
                    card_frame(ui).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let selected = self.show_favorites && self.search.trim().is_empty();
                        if widgets::nav_item(
                            ui,
                            Some(art::Art {
                                glyph: icons::STAR,
                                hue: art::hue::AMBER,
                            }),
                            tr("favorites.title"),
                            selected,
                            false,
                            Some(self.settings.favorite_tools.len() + self.settings.presets.len()),
                        )
                        .clicked()
                        {
                            self.show_favorites = true;
                            self.in_editor = false;
                            self.search.clear();
                        }
                    });
                    ui.add_space(10.0);
                }
                widgets::nav_list(ui, "categories", |ui| {
                    let mut chosen = None;
                    for (i, category) in Category::ALL.into_iter().enumerate() {
                        let selected = !self.show_favorites
                            && self.category == category
                            && self.search.is_empty();
                        let item = widgets::nav_item(
                            ui,
                            Some(art::category(category)),
                            category.label(),
                            selected,
                            false,
                            None,
                        );
                        if selected {
                            chosen = Some((i, item.rect));
                        }
                        if item.clicked() {
                            self.open_category(category);
                        }
                    }
                    chosen
                });
            });
    }
}
