//! The guide shown on the first start.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WelcomeAction {
    None,
    Back,
    Next,
    Finish,
}

/// A clamped welcome page with a scrollable body and persistent navigation.
/// Uses standard modal/focus behavior and the app's direction-aware controls.
/// How many pages the welcome guide has.
pub(super) const WELCOME_PAGES: usize = 3;

/// `shell_offer` is the right-click menu switch shown on the last page, if
/// the menu is still to be offered.
pub(super) fn welcome_dialog(
    ctx: &egui::Context,
    step: usize,
    shell_offer: Option<&mut bool>,
) -> egui::ModalResponse<WelcomeAction> {
    let pages: [_; WELCOME_PAGES] = [
        (
            "welcome.choose_title",
            "welcome.choose_body",
            icons::SLIDERS,
        ),
        ("welcome.start_title", "welcome.start_body", icons::PLAY),
        (
            "welcome.done_title",
            "welcome.done_body",
            icons::FOLDER_OPEN,
        ),
    ];
    let step = step.min(pages.len() - 1);
    let screen = ctx.content_rect();
    let focus_id = Id::unique("welcome_focus");
    let focus_next = ctx.data(|data| data.get_temp::<usize>(focus_id)) != Some(step);
    let modal = dialog_box(ctx, "welcome_guide").show(ctx, |ui| {
        ui.set_width((screen.width() - 64.0).clamp(1.0, 480.0));
        let p = theme::palette(ui);
        let mut action = WelcomeAction::None;
        dir::vertical(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("welcome.title")).strong());
                let width = widgets::button_width(ui, None, tr("welcome.skip"), Size::Regular);
                dir::at_end(ui, width, |ui| {
                    if widgets::button(ui, None, tr("welcome.skip"), Kind::Ghost, Size::Regular)
                        .clicked()
                    {
                        action = WelcomeAction::Finish;
                    }
                });
            });
            ui.add_space(12.0);
            // Room for everything around the text, the menu switch included,
            // so that the text needs no scrolling in the smallest window.
            let around = if shell_offer.is_some() { 260.0 } else { 200.0 };
            let body_height = (screen.height() - around).clamp(60.0, 330.0);
            // A larger zoom can leave less room; then the bar shows that there
            // is more, and the artwork gives way to the text.
            let is_low = body_height < 260.0;
            ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
            ScrollArea::vertical()
                .id_salt(("welcome_body", step))
                .min_scrolled_height(body_height)
                .max_height(body_height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        // Symbolic artwork is supplementary; the heading names the task.
                        if !is_low {
                            ui.label(RichText::new(pages[step].2).size(48.0).color(p.text_weak));
                            ui.add_space(12.0);
                        }
                        ui.add(
                            Label::new(RichText::new(tr(pages[step].0)).size(24.0).strong()).wrap(),
                        );
                    });
                    ui.add_space(8.0);
                    for paragraph in tr(pages[step].1).split("\n\n") {
                        ui.add_space(8.0);
                        ui.add(Label::new(paragraph).wrap());
                    }
                    if step == pages.len() - 1 {
                        ui.add_space(8.0);
                        ui.add(
                            Label::new(
                                RichText::new(tr("welcome.reassurance"))
                                    .small()
                                    .color(p.text_weak),
                            )
                            .wrap(),
                        );
                    }
                });
            ui.add_space(12.0);
            // Outside the scrolling text, so the choice is always in view.
            if step == pages.len() - 1
                && let Some(on) = shell_offer
            {
                line_rows(ui, |ui| {
                    widgets::pref_row(
                        ui,
                        tr("settings.shell_label"),
                        tr("settings.shell_short"),
                        |ui| {
                            widgets::switch(ui, on).on_hover_text(tr("settings.shell_hint"));
                        },
                    );
                });
                ui.add_space(12.0);
            }
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(trf(
                        "welcome.progress",
                        &[("step", &(step + 1).to_string())],
                    ))
                    .color(p.text_weak),
                );
            });
            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                if step > 0 {
                    let arrow = if dir::is_rtl() {
                        icons::ARROW_RIGHT
                    } else {
                        icons::ARROW_LEFT
                    };
                    if widgets::button(
                        ui,
                        Some(arrow),
                        tr("welcome.back"),
                        Kind::Secondary,
                        Size::Regular,
                    )
                    .clicked()
                    {
                        action = WelcomeAction::Back;
                    }
                }
                let label = if step == pages.len() - 1 {
                    "welcome.finish"
                } else {
                    "welcome.next"
                };
                let width = widgets::button_width(ui, None, tr(label), Size::Regular);
                dir::at_end(ui, width, |ui| {
                    let response =
                        widgets::button(ui, None, tr(label), Kind::Primary, Size::Regular);
                    if focus_next {
                        response.request_focus();
                    }
                    if response.clicked() {
                        action = if step == pages.len() - 1 {
                            WelcomeAction::Finish
                        } else {
                            WelcomeAction::Next
                        };
                    }
                });
            });
        });
        action
    });
    ctx.data_mut(|data| data.insert_temp(focus_id, step));
    modal
}

impl FmxApp {
    /// A short, dismissible introduction for first-time users.
    pub(super) fn welcome_window(&mut self, ctx: &egui::Context) {
        let Some(step) = self.welcome_step else {
            return;
        };
        let modal = welcome_dialog(ctx, step, self.welcome_shell_offer.as_mut());
        match modal.inner {
            WelcomeAction::Back => self.welcome_step = Some(step.saturating_sub(1)),
            WelcomeAction::Next => self.welcome_step = Some(step + 1),
            _ => {}
        }
        if modal.inner == WelcomeAction::Finish || modal.should_close() {
            // Only the last page shows the offer, so skipping the guide
            // earlier leaves the menu off; Settings can still add it.
            if let Some(add) = self.welcome_shell_offer.take() {
                self.settings.shell_menu_setup = true;
                if add && step >= WELCOME_PAGES - 1 && modal.inner == WelcomeAction::Finish {
                    self.shell_menu = true;
                    self.toggle_shell_menu();
                }
            }
            self.welcome_step = None;
            self.settings.welcome_seen = true;
            ctx.data_mut(|data| data.remove::<usize>(Id::unique("welcome_focus")));
        }
    }
}
