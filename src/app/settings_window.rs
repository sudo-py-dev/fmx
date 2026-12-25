//! The Settings dialog.
use super::*;

/// A section of the Settings window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SettingsTab {
    General,
    Queue,
    Updates,
    Programs,
    About,
}

impl SettingsTab {
    pub(super) const ALL: [Self; 5] = [
        Self::General,
        Self::Queue,
        Self::Updates,
        Self::Programs,
        Self::About,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::General => tr("settings.section_general_title"),
            Self::Queue => tr("settings.section_queue_title"),
            Self::Updates => tr("settings.section_updates_title"),
            Self::Programs => tr("settings.section_programs_title"),
            Self::About => tr("settings.section_about_title"),
        }
    }

    pub(super) fn art(self) -> art::Art {
        let (glyph, hue) = match self {
            Self::General => (art::glyph::SLIDERS, art::hue::BLUE),
            Self::Queue => (art::glyph::STACK, art::hue::VIOLET),
            Self::Updates => (art::glyph::DOWNLOAD, art::hue::GREEN),
            Self::Programs => (art::glyph::WRENCH, art::hue::AMBER),
            Self::About => (art::glyph::INFO, art::hue::SLATE),
        };
        art::Art { glyph, hue }
    }
}

impl FmxApp {
    /// Settings as a GNOME-style dialog: it fades and grows in over a
    /// dimmed window, and fades back out when closed.
    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        let time = if ctx.global_style().animation_time == 0.0 {
            0.0
        } else {
            theme::MOTION
        };
        let shown = ctx.animate_bool_with_time(
            egui::Id::unique("settings_dialog_shown"),
            self.show_settings,
            time,
        );
        if shown == 0.0 {
            return;
        }
        let eased = egui::emath::easing::cubic_out(shown);
        let screen = ctx.content_rect();
        // `size` is the frame's inner size, so account for its margins.
        let size = egui::vec2(
            SETTINGS_WIDTH.min((screen.width() - SETTINGS_SCREEN_MARGIN).max(0.0)),
            SETTINGS_HEIGHT.min((screen.height() - SETTINGS_SCREEN_MARGIN).max(0.0)),
        ) - egui::vec2(32.0, 20.0);
        let size = size.max(egui::Vec2::ZERO);
        let dark = ctx.global_style().visuals.dark_mode;
        let modal = egui::Modal::new(egui::Id::unique("settings_dialog"))
            .area(egui::Modal::default_area(egui::Id::unique("settings_dialog")).fade_in(false))
            .frame(egui::Frame::NONE)
            .backdrop_color(
                egui::Color32::from_black_alpha(if dark { 110 } else { 70 }).gamma_multiply(eased),
            )
            .show(ctx, |ui| {
                let p = theme::palette(ui);
                ui.multiply_opacity(eased);
                // Grows from 94 % around the window's center.
                let center = screen.center().to_vec2();
                let scale = 0.94 + 0.06 * eased;
                let transform = egui::emath::TSTransform::from_translation(center)
                    * egui::emath::TSTransform::from_scaling(scale)
                    * egui::emath::TSTransform::from_translation(-center);
                ui.with_visual_transform(transform, |ui| {
                    egui::Frame::new()
                        .fill(p.panel)
                        .stroke(ui.visuals().window_stroke)
                        .shadow(ui.visuals().window_shadow)
                        .corner_radius(ui.visuals().window_corner_radius)
                        .inner_margin(Margin::symmetric(16, 10))
                        .show(ui, |ui| {
                            ui.set_min_size(size);
                            ui.set_max_size(size);
                            dir::vertical(ui, |ui| {
                                if self.settings_header(ui) {
                                    self.show_settings = false;
                                }
                                ui.add_space(8.0);
                                self.settings_contents(ui, ctx);
                            });
                        });
                });
            });
        if self.show_settings
            && modal.is_top_modal
            && !modal.any_popup_open
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            self.show_settings = false;
        }
    }

    /// The dialog's centered title and round close button, like a libadwaita
    /// header bar. Returns `true` when the close button was clicked.
    pub(super) fn settings_header(&mut self, ui: &mut egui::Ui) -> bool {
        let p = theme::palette(ui);
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::hover());
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            tr("settings.title"),
            egui::FontId::proportional(15.5),
            p.text,
        );
        let close = egui::Rect::from_center_size(
            egui::pos2(
                dir::mirror_x(rect, rect.max.x - 24.0, 24.0) + 12.0,
                rect.center().y,
            ),
            egui::Vec2::splat(24.0),
        );
        let response = ui
            .interact(close, ui.scope_id().with("close"), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tr("action.close"));
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), tr("action.close"))
        });
        let hover = ui
            .ctx()
            .animate_bool_with_time(response.id, response.hovered(), theme::MOTION);
        ui.painter().circle_filled(
            close.center(),
            12.0,
            p.control.lerp_to_gamma(p.control_hover, hover),
        );
        ui.painter().text(
            close.center(),
            egui::Align2::CENTER_CENTER,
            icons::X,
            egui::FontId::proportional(13.0),
            p.text,
        );
        response.clicked()
    }

    pub(super) fn settings_contents(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if ui.available_width() < SETTINGS_COMPACT_WIDTH {
            ui.horizontal(|ui| {
                ComboBox::from_id_salt("settings_sections_compact")
                    .selected_text(self.settings_tab.label())
                    .show_ui(ui, |ui| {
                        dir::menu(ui, |ui| {
                            for tab in SettingsTab::ALL {
                                ui.selectable_value(&mut self.settings_tab, tab, tab.label());
                            }
                        });
                    });
                if widgets::icon_button(
                    ui,
                    icons::INFO,
                    tr("welcome.reopen"),
                    Kind::Ghost,
                    Size::Regular,
                )
                .clicked()
                {
                    self.show_settings = false;
                    self.welcome_step = Some(0);
                }
            });
            ui.add_space(8.0);
            self.settings_page_area(ui, ctx);
            return;
        }
        ui.horizontal_top(|ui| {
            // Section list on the start edge, like most apps' preferences.
            dir::vertical(ui, |ui| {
                ui.set_width(SETTINGS_NAV_WIDTH);
                ui.spacing_mut().item_spacing.y = 3.0;
                theme::page_scroll()
                    .id_salt("settings_navigation")
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        widgets::nav_list(ui, "settings_sections", |ui| {
                            let mut chosen = None;
                            for (i, tab) in SettingsTab::ALL.into_iter().enumerate() {
                                let news = tab == SettingsTab::Updates && self.update_news();
                                let selected = self.settings_tab == tab;
                                let item = widgets::nav_item(
                                    ui,
                                    Some(tab.art()),
                                    tab.label(),
                                    selected,
                                    false,
                                    news.then_some(1),
                                );
                                if selected {
                                    chosen = Some((i, item.rect));
                                }
                                if item.clicked() {
                                    self.settings_tab = tab;
                                }
                            }
                            chosen
                        });
                        // Keep help outside the preferences pages and visible while they scroll.
                        ui.add_space((ui.available_height() - 58.0).max(12.0));
                        ui.separator();
                        if ui
                            .add_sized(
                                [SETTINGS_NAV_WIDTH, 44.0],
                                egui::Button::new(icons::label(icons::INFO, tr("welcome.reopen")))
                                    .frame(false)
                                    .wrap(),
                            )
                            .clicked()
                        {
                            self.show_settings = false;
                            self.welcome_step = Some(0);
                        }
                    });
            });
            ui.add_space(12.0);
            let right_width = ui.available_width();
            dir::vertical(ui, |ui| {
                ui.set_width(right_width);
                ui.set_max_width(right_width);
                self.settings_page_area(ui, ctx);
            });
        });
    }

    pub(super) fn settings_page_area(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // Each section fades and rises in.
        let tab = self.settings_tab as u8;
        widgets::navigation(ui, "settings", 0, tab.into(), tab, |ui, _| {
            theme::page_scroll()
                .id_salt(("settings_page", tab))
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    self.settings_page(ui, ctx);
                    ui.add_space(8.0);
                });
        });
    }
}
