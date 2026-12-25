//! The numbered steps of the editor.
use super::*;

/// Where a step of the task editor stands.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StepState {
    /// Waiting for an earlier step.
    Waiting,
    /// The step to do now.
    Current,
    Done,
}

impl StepState {
    /// The first step: done, or the one to do now.
    pub(super) fn first(done: bool) -> Self {
        if done { Self::Done } else { Self::Current }
    }

    /// A later step, which waits until it can be done.
    pub(super) fn later(ready: bool) -> Self {
        if ready { Self::Current } else { Self::Waiting }
    }
}

/// One numbered step of the task editor: a card with a badge, a title and a
/// short explanation above its controls.
pub(super) fn step(
    ui: &mut egui::Ui,
    number: usize,
    state: StepState,
    title: &str,
    help: &str,
    content: impl FnOnce(&mut egui::Ui),
) {
    card(ui, |ui| {
        step_header(ui, number, state, title, help);
        ui.add_space(12.0);
        content(ui);
    });
}

/// Like [`step`], as a card of exactly `size` for one side of the editor.
pub(super) fn step_panel(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    number: usize,
    state: StepState,
    title: &str,
    help: &str,
    content: impl FnOnce(&mut egui::Ui),
) {
    let margin = 14;
    // The frame's margin and stroke on both sides.
    let inner = (size - egui::Vec2::splat(f32::from(margin) * 2.0 + 2.0)).max(egui::Vec2::ZERO);
    ui.allocate_ui_with_layout(size, dir::column(), |ui| {
        card_frame(ui)
            .inner_margin(Margin::same(margin))
            .show(ui, |ui| {
                ui.set_min_size(inner);
                ui.set_max_size(inner);
                step_header(ui, number, state, title, help);
                ui.add_space(10.0);
                content(ui);
            });
    });
}

/// Once files are chosen the stacked editor drops the first step's
/// explanation, so the settings below it start higher on the page.
pub(super) fn stacked_files_help(help: &str, files_chosen: bool) -> &str {
    if files_chosen { "" } else { help }
}

/// A step's badge, title and one-line explanation.
pub(super) fn step_header(
    ui: &mut egui::Ui,
    number: usize,
    state: StepState,
    title: &str,
    help: &str,
) {
    let p = theme::palette(ui);
    // The text gets exactly the width beside the badge, so a long line wraps
    // instead of pushing the card wider than its column.
    let width = ui.available_width();
    ui.horizontal(|ui| {
        ui.set_max_width(width);
        widgets::step_badge(
            ui,
            number,
            state == StepState::Done,
            state != StepState::Waiting,
        );
        ui.add_space(4.0);
        let text_width = (width - widgets::STEP_BADGE - 4.0 - ui.spacing().item_spacing.x).max(1.0);
        dir::vertical(ui, |ui| {
            ui.set_max_width(text_width);
            ui.spacing_mut().item_spacing.y = 2.0;
            // Wrapped, so a long line in a narrow card never pushes it wider.
            ui.add(Label::new(RichText::new(title).strong().size(16.5)).wrap());
            if !help.is_empty() {
                ui.add(Label::new(RichText::new(help).color(p.text_weak)).wrap());
            }
        });
    });
}
