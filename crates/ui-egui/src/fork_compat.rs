//! Fork: what the fork's own panels (Auto Cut, Music Suggestions, Sequence Library, Speaker
//! Captions, Track Views and the rest) still draw with since upstream moved its panels onto the
//! craft widget framework: the colours of the current theme under the names those panels use, a
//! drop-down over egui's combo box, and the drag helpers on the framework's drag session.
//!
//! The colours come from the theme the user picked (Settings ▸ Appearance), so every theme
//! applies to these panels too.

use std::sync::Arc;

use craft::ui::runtime::drag;
use craft::ui::runtime::env::Env;
use egui::{Color32, FontId};

use crate::drag::DragPayload;

/// The theme colours a fork panel paints with.
#[derive(Clone, Copy, Debug)]
pub struct Tokens {
    pub text: Color32,
    pub text_dim: Color32,
    pub text_faint: Color32,
    pub accent: Color32,
    pub hover: Color32,
    pub focus: Color32,
    pub field_border: Color32,
    pub panel_bg: Color32,
}

fn c(rgba: craft::theme::Rgba) -> Color32 {
    let [r, g, b, a] = rgba.0;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

impl Tokens {
    /// The current theme's colours for `ui`.
    pub fn of(ui: &egui::Ui) -> Self {
        let t = &Env::of(ui).tokens.color;
        Self {
            text: c(t.text.normal),
            text_dim: c(t.text.muted),
            text_faint: c(t.text.faint),
            accent: c(t.accent.solid),
            hover: c(t.state.hover),
            focus: c(t.accent.solid),
            field_border: c(t.line.control_edge),
            panel_bg: c(t.surface.panel),
        }
    }

    /// The interface font at `size` points.
    pub fn ui(size: f32) -> FontId {
        FontId::proportional(size)
    }
}

/// A drop-down: egui's combo box under the names the fork's panels use.
pub struct Dropdown<'a>(egui::ComboBox<'a>);

impl Dropdown<'_> {
    pub fn from_id_salt(id: impl std::hash::Hash + std::fmt::Debug) -> Self {
        Self(egui::ComboBox::from_id_salt(id))
    }
    #[must_use]
    pub fn width(self, w: f32) -> Self {
        Self(self.0.width(w))
    }
    #[must_use]
    pub fn selected_text(self, text: impl Into<egui::WidgetText>) -> Self {
        Self(self.0.selected_text(text))
    }
    pub fn show_ui<R>(self, ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> egui::InnerResponse<Option<R>> {
        self.0.show_ui(ui, add)
    }
}

/// Start dragging `payload` from `response` (a fork panel's own row), as the framework's lists do.
pub(crate) fn start_drag(ui: &egui::Ui, response: &egui::Response, payload: DragPayload, app: &crate::FilmcraftApp) {
    let preview = payload.preview(app);
    drag::start(ui.ctx(), response.id, &Env::of(ui).view(), Arc::new(payload), Vec::new(), preview);
}

/// Start dragging an effect (`preset:` and `lumetri:` names included) from `response`.
pub(crate) fn start_drag_effect(ui: &egui::Ui, response: &egui::Response, effect: &str, app: &crate::FilmcraftApp) {
    start_drag(ui, response, DragPayload::Effect(effect.to_string()), app);
}
