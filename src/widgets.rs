//! Custom widgets with animated hover/press states: buttons, sidebar items,
//! status chips, smooth progress bars, empty states, and toast notifications.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Pos2, Rect, Response, Sense,
    Stroke, StrokeKind, TextStyle, Vec2, WidgetInfo, emath,
};

use crate::art::Art;
use crate::dir;
use crate::theme::{
    self, BUTTON_HEIGHT, MOTION, Palette, RADIUS, SMALL_BUTTON_HEIGHT, VALUE_MOTION,
};

mod areas;
mod buttons;
#[cfg(test)]
mod card_title_tests;
mod cards;
#[cfg(test)]
mod flag_tests;
mod nav;
mod progress;
mod rows;
mod segmented;
#[cfg(test)]
mod tests;
mod toasts;
#[cfg(test)]
mod tool_grid_bounds_tests;
mod window_bar;

pub use areas::*;
pub use buttons::*;
pub use cards::*;
pub use nav::*;
pub use progress::*;
pub use rows::*;
pub use segmented::*;
pub use toasts::*;
pub use window_bar::*;

const LARGE_BUTTON_HEIGHT: f32 = 40.0;
const SEGMENT_HEIGHT: f32 = 28.0;
const SEGMENT_PAD: f32 = 12.0;
/// The track's margin around a toggle group's items.
const SEGMENT_INSET: f32 = 3.0;
pub const STEP_BADGE: f32 = 28.0;

const FOCUS_RING: f32 = 2.0;
const ICON_GAP: f32 = 7.0;
const DISABLED_OPACITY: f32 = 0.45;

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t.clamp(0.0, 1.0))
}

/// Animation progress of a boolean state, respecting the global motion setting.
fn animate(ui: &egui::Ui, id: Id, on: bool, seconds: f32) -> f32 {
    let time = if ui.style().animation_time == 0.0 {
        0.0
    } else {
        seconds
    };
    ui.ctx().animate_bool_with_time(id, on, time)
}
