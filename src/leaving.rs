//! The question before FMX closes while jobs are unfinished.

use eframe::egui::{self, RichText};

use crate::dir;
use crate::i18n::{tr, trf};
use crate::theme;
use crate::update;
use crate::widgets::{self, Kind, Size};

/// Why FMX is about to close.
#[derive(Clone, Debug)]
pub enum Leaving {
    /// The person closed the window.
    Close,
    /// An installed update starts the new version.
    Restart,
    /// The setup that updates FMX on Windows closes it by itself.
    Update(update::Release),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Stay,
    Leave,
}

const WIDTH: f32 = 400.0;

/// Asks whether to stop the `unfinished` jobs; `None` until answered.
pub fn ask(ctx: &egui::Context, modal: egui::Modal, unfinished: usize) -> Option<Answer> {
    let width = (ctx.content_rect().width() - 64.0).clamp(1.0, WIDTH);
    let response = modal.show(ctx, |ui| {
        ui.set_width(width);
        dir::vertical(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(tr("leave.title")).heading()).wrap());
            ui.add_space(8.0);
            let body = trf("leave.body", &[("count", &unfinished)]);
            let weak = theme::palette(ui).text_weak;
            ui.add(egui::Label::new(RichText::new(body).color(weak)).wrap());
            ui.add_space(16.0);
            let button = |ui: &mut egui::Ui, label, kind| {
                widgets::button(ui, None, tr(label), kind, Size::Regular).clicked()
            };
            ui.horizontal_wrapped(|ui| {
                if button(ui, "leave.stay", Kind::Primary) {
                    return Some(Answer::Stay);
                }
                button(ui, "leave.stop", Kind::Danger).then_some(Answer::Leave)
            })
            .inner
        })
    });
    if response.should_close() {
        return Some(Answer::Stay);
    }
    response.inner.inner
}
