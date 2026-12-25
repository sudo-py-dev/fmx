//! Short notices at the bottom of the window.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Error,
}

pub(super) struct Toast {
    pub(super) text: String,
    pub(super) kind: ToastKind,
    pub(super) born: Instant,
    /// A button on the toast, such as "Undo", and the id [`Toasts::show`]
    /// returns when it is pressed.
    pub(super) action: Option<(String, u64)>,
}

/// Short-lived notifications in the bottom-right corner that fade in and out.
#[derive(Default)]
pub struct Toasts {
    pub(super) items: Vec<Toast>,
    pub(super) next_action: u64,
}

#[cfg(all(test, target_os = "linux"))]
impl Toasts {
    pub fn len(&self) -> usize {
        self.items.len()
    }
}

pub(super) const TOAST_LIFETIME: Duration = Duration::from_secs(4);
/// Long enough to notice a mistake and press the toast's button.
pub(super) const TOAST_ACTION_LIFETIME: Duration = Duration::from_secs(8);
pub(super) const TOAST_ERROR_LIFETIME: Duration = Duration::from_secs(8);
pub(super) const TOAST_FADE: f32 = 0.25;
pub(super) const MAX_TOASTS: usize = 4;

impl Toasts {
    pub fn push(&mut self, kind: ToastKind, text: impl Into<String>) {
        if self.items.len() == MAX_TOASTS {
            self.items.remove(0);
        }
        self.items.push(Toast {
            text: text.into(),
            kind,
            born: Instant::now(),
            action: None,
        });
    }

    /// Shows a toast with a button, such as "Undo". Returns the id that
    /// [`Toasts::show`] gives back when the button is pressed.
    pub fn push_action(
        &mut self,
        kind: ToastKind,
        text: impl Into<String>,
        action: impl Into<String>,
    ) -> u64 {
        self.push(kind, text);
        self.next_action += 1;
        if let Some(toast) = self.items.last_mut() {
            toast.action = Some((action.into(), self.next_action));
        }
        self.next_action
    }

    /// Draws the toasts. Returns the id of the toast button pressed, if any.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<u64> {
        let lifetime = |t: &Toast| {
            if t.action.is_some() {
                TOAST_ACTION_LIFETIME
            } else if t.kind == ToastKind::Error {
                TOAST_ERROR_LIFETIME
            } else {
                TOAST_LIFETIME
            }
        };
        self.items.retain(|t| t.born.elapsed() < lifetime(t));
        if self.items.is_empty() {
            return None;
        }
        let mut acted = None;
        let reduce_motion = ctx.global_style().animation_time == 0.0;
        let mut dismissed = None;
        egui::Area::new(Id::unique("toasts"))
            .anchor(
                if dir::is_rtl() {
                    Align2::LEFT_BOTTOM
                } else {
                    Align2::RIGHT_BOTTOM
                },
                Vec2::new(if dir::is_rtl() { 16.0 } else { -16.0 }, -16.0),
            )
            .order(egui::Order::Foreground)
            .interactable(true)
            .show(ctx, |ui| {
                let p = theme::palette(ui);
                for (i, toast) in self.items.iter().enumerate() {
                    let age = toast.born.elapsed().as_secs_f32();
                    let left = lifetime(toast).as_secs_f32() - age;
                    let alpha = if reduce_motion {
                        1.0
                    } else {
                        (age / TOAST_FADE).min(left / TOAST_FADE).clamp(0.0, 1.0)
                    };
                    let (icon, accent) = match toast.kind {
                        ToastKind::Success => (crate::icons::CHECK_CIRCLE, p.success),
                        ToastKind::Error => (crate::icons::WARNING, p.danger),
                    };
                    ui.scope(|ui| {
                        ui.multiply_opacity(alpha);
                        // Slide up slightly while fading in.
                        ui.add_space((1.0 - alpha) * 8.0);
                        let frame = egui::Frame::popup(ui.style())
                            .fill(p.surface)
                            .stroke(Stroke::new(1.0, accent.gamma_multiply(0.6)));
                        let response = frame
                            .show(ui, |ui| {
                                ui.set_max_width(380.0);
                                // The icon at the start and the button at the end,
                                // in either reading direction; a row from the
                                // right would stretch the toast to its widest.
                                ui.horizontal(|ui| {
                                    let mut action = |ui: &mut egui::Ui| {
                                        if let Some((label, id)) = &toast.action
                                            && button(ui, None, label, Kind::Secondary, Size::Small)
                                                .clicked()
                                        {
                                            acted = Some((i, *id));
                                        }
                                    };
                                    let mark = egui::RichText::new(icon).size(18.0);
                                    if dir::is_rtl() {
                                        action(ui);
                                        ui.label(&toast.text);
                                        ui.colored_label(accent, mark);
                                    } else {
                                        ui.colored_label(accent, mark);
                                        ui.label(&toast.text);
                                        action(ui);
                                    }
                                });
                            })
                            .response
                            .interact(Sense::click());
                        if response.clicked() {
                            dismissed = Some(i);
                        }
                    });
                }
            });
        if let Some((i, _)) = acted {
            dismissed = Some(i);
        }
        if let Some(i) = dismissed {
            self.items.remove(i);
        }
        ctx.request_repaint_after(Duration::from_millis(16));
        acted.map(|(_, id)| id)
    }
}
