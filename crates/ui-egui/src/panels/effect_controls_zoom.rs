//! Fork: zooming Effect Controls' keyframe area with the mouse wheel, and Shift snapping its
//! playhead to keyframes.
//!
//! The keyframe area normally shows the whole clip. Over it (the ruler, the clip's bar and the
//! keyframe rows) the wheel zooms about the pointer; Shift + wheel (or a sideways swipe) moves the
//! zoomed view along the clip. Over the effect list the wheel still scrolls the rows. The view is
//! kept per clip in [`crate::state::UiState::effect_controls_zoom`] as fractions of the clip, so
//! every drawing of the area maps time to x through [`x_of`] and back through [`frac_at`].
//!
//! Dragging on the ruler with Shift held puts the playhead on the nearest keyframe of the clips
//! shown (or the clip's start or end) within [`SNAP_PX`].
//!
//! Kept in its own file so upstream FilmCraft updates rarely touch it.

use egui::{Pos2, Rect};
use filmcraft_project::TrackItem;
use filmcraft_time::{FrameRate, Tick};

use crate::FilmcraftApp;

/// How close (points) the playhead must come to a keyframe for Shift to snap it there.
pub(crate) const SNAP_PX: f32 = 10.0;
/// The narrowest view: this many frames across the area.
const MIN_FRAMES: f64 = 4.0;
/// Zoom per point of wheel movement (a wheel notch is 40 points: ×1.2).
const ZOOM_PER_POINT: f64 = 0.005;

/// The stretch of `clip` shown: (start, length) as fractions of the clip; (0, 1) when not zoomed.
pub(crate) fn view(app: &FilmcraftApp, clip: u64) -> (f64, f64) {
    match app.ui.effect_controls_zoom {
        Some((c, start, len)) if c == clip && len.is_finite() && len > 0.0 && len < 1.0 => (start, len),
        _ => (0.0, 1.0),
    }
}

/// The x of fraction `f` of the clip in `lane`.
pub(crate) fn x_of(lane: &Rect, v: (f64, f64), f: f64) -> f32 {
    lane.min.x + ((f - v.0) / v.1) as f32 * lane.width()
}

/// The fraction of the clip at `x` in `lane` (not clamped).
pub(crate) fn frac_at(lane: &Rect, v: (f64, f64), x: f32) -> f64 {
    v.0 + f64::from((x - lane.min.x) / lane.width().max(1.0)) * v.1
}

/// Whether fraction `f` of the clip is inside the view (with a little slack for a keyframe's half).
pub(crate) fn shown(v: (f64, f64), f: f64) -> bool {
    f >= v.0 - 0.01 * v.1 && f <= v.0 + v.1 * 1.01
}

/// Keep a view inside the clip and no narrower than [`MIN_FRAMES`] frames.
fn clamp_view(start: f64, len: f64, min_len: f64) -> (f64, f64) {
    let len = len.clamp(min_len.min(1.0), 1.0);
    (start.clamp(0.0, 1.0 - len), len)
}

/// Wheel over `area` (the keyframe area): zoom about the pointer, or with Shift (or a sideways
/// swipe) move the view. The wheel is taken from the frame's input, so the rows don't also scroll.
pub(crate) fn wheel(app: &mut FilmcraftApp, ui: &egui::Ui, area: Rect, lane: &Rect, clip: u64, it: &TrackItem, rate: FrameRate) {
    let ctx = ui.ctx().clone();
    let Some(p) = ctx.pointer_hover_pos() else { return };
    if !area.contains(p) || !ui.rect_contains_pointer(area) {
        return;
    }
    // the wheel here belongs to the zoom: the rows' scroll area must not see it, nor what is
    // left of its smoothing on the following frames
    ctx.input_mut(|i| i.smooth_scroll_delta = egui::Vec2::ZERO);
    let w = crate::panels::timeline::interact::wheel_input(&ctx);
    if w.delta == egui::Vec2::ZERO && (w.pinch - 1.0).abs() < 1e-4 {
        return;
    }
    let shift = ctx.input(|i| i.modifiers.shift);
    let v = view(app, clip);
    let frames = it.duration.0.max(1) as f64 / rate.frame_duration().0.max(1) as f64;
    let min_len = MIN_FRAMES / frames.max(1.0);
    let sideways = if w.delta.x.abs() > w.delta.y.abs() {
        Some(w.delta.x)
    } else if shift {
        Some(w.delta.y)
    } else {
        None
    };
    let next = match sideways {
        Some(d) => clamp_view(v.0 - f64::from(d / lane.width().max(1.0)) * v.1, v.1, min_len),
        None => {
            let factor = if (w.pinch - 1.0).abs() > 1e-4 { f64::from(w.pinch) } else { (1.0 + f64::from(w.delta.y) * ZOOM_PER_POINT).clamp(0.5, 2.0) };
            let anchor = frac_at(lane, v, p.x.clamp(lane.min.x, lane.max.x));
            let len = (v.1 / factor).clamp(min_len.min(1.0), 1.0);
            // the time under the pointer stays under it
            let start = anchor - (anchor - v.0) * len / v.1;
            clamp_view(start, len, min_len)
        }
    };
    app.ui.effect_controls_zoom = (next.1 < 0.999_999).then_some((clip, next.0, next.1));
}

/// The playhead time for a press at `pos` on the ruler: on a frame, or with `shift` on the nearest
/// keyframe of `clips` (timeline time) or the clip's start or end, when one is within [`SNAP_PX`].
pub(crate) fn scrub_time(lane: &Rect, v: (f64, f64), it: &TrackItem, rate: FrameRate, pos: Pos2, shift: bool, keys: &[Tick]) -> Tick {
    let f = frac_at(lane, v, pos.x).clamp(0.0, 1.0);
    let tk = rate.snap_nearest(it.start + Tick((f * it.duration.0 as f64) as i64));
    if !shift {
        return tk;
    }
    let ticks_per_px = it.duration.0.max(1) as f64 * v.1 / f64::from(lane.width().max(1.0));
    let reach = f64::from(SNAP_PX) * ticks_per_px;
    let exact = it.start.0 as f64 + f * it.duration.0 as f64;
    keys.iter()
        .copied()
        .chain([it.start, (it.end() - Tick(1)).max(it.start)])
        .filter(|k| *k >= it.start && *k <= it.end())
        .map(|k| (k, (k.0 as f64 - exact).abs()))
        .filter(|(_, d)| *d <= reach)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(tk, |(k, _)| k)
}

/// The timeline times of every keyframe on `clips` (their effects' parameters and masks).
pub(crate) fn keyframe_times(clips: &[&TrackItem]) -> Vec<Tick> {
    let mut out = Vec::new();
    for it in clips {
        for e in &it.effects {
            let params = e.params.values().chain(e.masks.iter().flat_map(|m| [&m.path, &m.feather, &m.opacity, &m.expansion]));
            for p in params {
                out.extend(p.keyframes.iter().map(|k| super::effect_controls::timeline_time_of(it, k.time)));
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}
