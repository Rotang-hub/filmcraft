//! Fork feature: a hairline between the timeline's tracks, so an empty track still reads as a
//! row of its own (as the timeline drew it before the craft Timeline widget).
//!
//! Kept in its own file so upstream FilmCraft updates rarely touch it.

use craft::timeline::TrackKind;
use egui::{Rect, Stroke, pos2};

use crate::FilmcraftApp;
use crate::fork_compat::Tokens;

/// The lines under each video and audio track the Timeline in `rect` laid out, and one above the
/// top video track; each is clipped to the part of its row on screen.
pub(super) fn paint(app: &FilmcraftApp, ui: &egui::Ui, rect: Rect) {
    let t = Tokens::of(ui);
    let stroke = Stroke::new(1.0, t.field_border.gamma_multiply(0.55));
    let top_video = app.tl.rows.iter().filter(|r| r.kind == TrackKind::Video).map(|r| r.rect.min.y).reduce(f32::min);
    for row in app.tl.rows.iter().filter(|r| matches!(r.kind, TrackKind::Video | TrackKind::Audio)) {
        let shown = row.visible.intersect(rect);
        if !shown.is_positive() {
            continue;
        }
        let painter = ui.painter().with_clip_rect(shown.expand2(egui::vec2(0.0, 0.5)).intersect(ui.clip_rect()));
        let y = row.rect.max.y - 0.5;
        painter.line_segment([pos2(shown.min.x, y), pos2(shown.max.x, y)], stroke);
        if row.kind == TrackKind::Video && top_video == Some(row.rect.min.y) {
            let y = row.rect.min.y + 0.5;
            painter.line_segment([pos2(shown.min.x, y), pos2(shown.max.x, y)], stroke);
        }
    }
}
