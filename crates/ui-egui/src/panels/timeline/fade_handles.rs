//! Fade handles (custom feature of this fork), like Premiere Pro: hover a clip and a small handle
//! shows at each top corner; drag one inward and the clip fades in (or out) over that length.
//! Dragging it back to the corner removes the fade. One drag is one undo step.
//!
//! The fade is a one-sided transition (`timeline.setFade`, `crates/engine/src/fade_handles.rs`),
//! drawn here as Premiere draws a fade: the faded part of the clip shaded over a ramp that rises
//! from the clip's bottom corner to the top where the fade ends (a straight line on video, a
//! constant power curve on audio), with the handle on top at its end.
//!
//! Automation ids: `timeline.fadeHandle.<clip>.in` / `.out` (the hovered clip's handles).
//!
//! Drawn over the Timeline widget after it is shown, from the rows and time axis it laid out; the
//! handles sit in a foreground layer, so a press on one is the handle's and not a trim's.
//!
//! Kept in its own file so upstream FilmCraft updates rarely touch it.

use craft::timeline::ui::{TimeAxis, TimelineRow};
use egui::{Color32, CursorIcon, Order, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use filmcraft_engine::fade_handles::{FadeEdge, fade_of, has_crossfade};
use filmcraft_project::{ClipId, Sequence, TrackId, TrackItem};
use filmcraft_time::Tick;
use serde_json::json;

use crate::FilmcraftApp;
use crate::fork_compat::Tokens;
use crate::state::Tool;

/// Side of the drawn handle (points).
const HANDLE: f32 = 7.0;
/// How far from the clip's corner the handle of a clip with no fade sits (points).
const INSET: f32 = 6.0;
/// How far below the clip's top the handle's centre is (points).
const DROP: f32 = 4.5;
/// Half the width of the area a press grabs the handle in (points).
const GRAB: f32 = 7.0;
/// How far the grab area reaches above and below the handle's centre (points): only a thin band
/// at the top of the clip, so the rest of each edge still trims.
const GRAB_UP: f32 = 6.0;
const GRAB_DOWN: f32 = 2.5;
/// Narrowest clip (points) that shows handles: a sliver keeps its trim edges.
const MIN_CLIP_W: f32 = 28.0;

/// A handle drag in progress (kept in egui's temp data).
#[derive(Clone, Copy, Debug)]
struct FadeDrag {
    clip: ClipId,
    track: TrackId,
    edge: FadeEdge,
    /// The fade's length now (as last sent), and whether a change was sent yet (the first begins
    /// the undo step, the rest merge into it).
    duration: Tick,
    begun: bool,
}

fn drag_id() -> egui::Id {
    egui::Id::NULL.with("filmcraft-fade-handle-drag")
}

/// One laid-out lane: the row's rectangle, where its time 0 is, and the part on screen.
struct Lane<'a> {
    row: &'a TimelineRow,
    axis: &'a TimeAxis,
    shown: Rect,
}

impl Lane<'_> {
    fn x_of(&self, t: Tick) -> f32 {
        self.axis.x_of(t, self.row.lane_left)
    }
    fn tick_at(&self, x: f32) -> Tick {
        self.axis.tick_at(x, self.row.lane_left)
    }
    fn track(&self) -> TrackId {
        TrackId(self.row.track.0)
    }
    /// The clip body for a clip spanning `start..end`, as the Timeline draws it.
    fn body(&self, start: Tick, end: Tick) -> Rect {
        let x0 = self.x_of(start);
        Rect::from_min_max(pos2(x0, self.row.rect.min.y + 1.0), pos2(self.x_of(end).max(x0 + 1.0), self.row.rect.max.y - 1.0))
    }
}

fn lanes<'a>(rows: &'a [TimelineRow], axis: &'a TimeAxis, clip: Rect) -> Vec<Lane<'a>> {
    rows.iter()
        .filter(|r| matches!(r.kind, craft::timeline::TrackKind::Video | craft::timeline::TrackKind::Audio))
        .filter_map(|row| {
            let mut shown = row.visible.intersect(clip);
            shown.min.x = shown.min.x.max(row.lane_left);
            shown.is_positive().then_some(Lane { row, axis, shown })
        })
        .collect()
}

/// Where the handle of `edge` is drawn on a clip body, for a fade `fade` long.
fn handle_center(lane: &Lane<'_>, body: Rect, it: &TrackItem, edge: FadeEdge, fade: Tick) -> Pos2 {
    let y = body.min.y + DROP;
    let x = match edge {
        FadeEdge::In if fade > Tick::ZERO => lane.x_of(it.start + fade).max(body.min.x + INSET),
        FadeEdge::In => body.min.x + INSET,
        FadeEdge::Out if fade > Tick::ZERO => lane.x_of(it.end() - fade).min(body.max.x - INSET),
        FadeEdge::Out => body.max.x - INSET,
    };
    pos2(x, y)
}

fn grab_rect(c: Pos2) -> Rect {
    Rect::from_min_max(pos2(c.x - GRAB, c.y - GRAB_UP), pos2(c.x + GRAB, c.y + GRAB_DOWN))
}

fn paint_handle(p: &egui::Painter, c: Pos2, hot: bool, t: &Tokens) {
    let r = Rect::from_center_size(c, vec2(HANDLE, HANDLE));
    p.rect_filled(r, 1.0, if hot { t.accent } else { Color32::WHITE });
    p.rect_stroke(r, 1.0, Stroke::new(1.0, Color32::from_black_alpha(200)), StrokeKind::Outside);
}

/// The fade's length for a pointer at `x` dragging `edge` of clip `it`.
fn duration_at(lane: &Lane<'_>, it: &TrackItem, edge: FadeEdge, x: f32) -> Tick {
    let t = lane.tick_at(x);
    match edge {
        FadeEdge::In => t - it.start,
        FadeEdge::Out => it.end() - t,
    }
    .max(Tick::ZERO)
}

/// Draw a one-sided transition (a fade) the way Premiere draws one: the faded part of the clip
/// shaded over a ramp (a straight line on video, a constant power curve on audio).
fn draw_ramp(p: &egui::Painter, area: Rect, fade_in: bool, audio: bool) {
    if area.width() <= 0.0 || area.height() <= 0.0 {
        return;
    }
    let cp = p.with_clip_rect(area.intersect(p.clip_rect()));
    let level = |u: f32| if audio { (u * std::f32::consts::FRAC_PI_2).sin() } else { u };
    let n = if audio { 24 } else { 1 };
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let u = i as f32 / n as f32;
            let v = if fade_in { level(u) } else { level(1.0 - u) };
            pos2(area.min.x + area.width() * u, area.max.y - area.height() * v)
        })
        .collect();
    for w in pts.windows(2) {
        if let [a, b] = w {
            cp.add(egui::Shape::convex_polygon(vec![pos2(a.x, area.min.y), *a, *b, pos2(b.x, area.min.y)], Color32::from_black_alpha(90), Stroke::NONE));
        }
    }
    cp.add(egui::Shape::line(pts.iter().map(|q| *q + vec2(0.0, 1.0)).collect(), Stroke::new(1.0, Color32::from_black_alpha(160))));
    cp.add(egui::Shape::line(pts, Stroke::new(1.5, Color32::WHITE)));
}

/// The fade handles and fade ramps over the Timeline `ui` just showed in `rect`.
pub(super) fn overlay(app: &mut FilmcraftApp, ui: &mut egui::Ui, seq: &Sequence, rect: Rect) {
    if std::env::var_os("TMP_NO_FADE").is_some() {
        return;
    }
    let ctx = ui.ctx().clone();
    let held: Option<FadeDrag> = ctx.data(|d| d.get_temp(drag_id()));
    if app.ui.tool != Tool::Selection || !app.tl.lays_out(app.session.state.active_sequence) {
        if held.is_some() {
            ctx.data_mut(|d| d.remove::<FadeDrag>(drag_id()));
        }
        return;
    }
    let t = Tokens::of(ui);
    let clip_rect = rect.intersect(ui.clip_rect());
    let base = ui.scope_id().with("fade-handles");
    let top = ctx.layer_painter(egui::LayerId::new(Order::Foreground, base)).with_clip_rect(clip_rect);
    let rate = seq.settings.frame_rate.sane();
    let pointer = ctx.input(|i| i.pointer.latest_pos());
    let (rows, Some(axis)) = (app.tl.rows.clone(), app.tl.axis) else { return };
    let lanes = lanes(&rows, &axis, clip_rect);

    // ---- the ramps of the one-sided fades in view
    for lane in &lanes {
        let Some(tr) = seq.track(lane.track()) else { continue };
        let painter = ui.painter().with_clip_rect(lane.shown);
        let audio = lane.row.kind == craft::timeline::TrackKind::Audio;
        for trn in &tr.transitions {
            let fade_in = match (trn.from, trn.to) {
                (None, Some(_)) => true,
                (Some(_), None) => false,
                _ => continue,
            };
            let area = Rect::from_min_max(pos2(lane.x_of(trn.start), lane.row.rect.min.y + 1.0), pos2(lane.x_of(trn.end()), lane.row.rect.max.y - 1.0));
            if area.max.x >= lane.shown.min.x && area.min.x <= lane.shown.max.x {
                draw_ramp(&painter, area, fade_in, audio);
            }
        }
    }

    // ---- which clip's handles show: the one being dragged, else the one under the pointer
    let target = held.map(|d| (d.track, d.clip)).or_else(|| {
        let p = pointer?;
        let lane = lanes.iter().find(|l| l.shown.contains(p))?;
        let tr = seq.track(lane.track())?;
        let tick = lane.tick_at(p.x);
        let near = |x: f32| (x - p.x).abs() <= GRAB;
        let it = tr.item_at(tick).or_else(|| tr.items.iter().find(|it| near(lane.x_of(it.start)) || near(lane.x_of(it.end()))))?;
        Some((lane.track(), it.id))
    });
    let Some((track, clip)) = target else { return };
    let (Some(lane), Some(tr)) = (lanes.iter().find(|l| l.track() == track), seq.track(track)) else {
        ctx.data_mut(|d| d.remove::<FadeDrag>(drag_id()));
        return;
    };
    let Some(it) = tr.item(clip).filter(|_| !tr.locked) else {
        ctx.data_mut(|d| d.remove::<FadeDrag>(drag_id()));
        return;
    };
    let body = lane.body(it.start, it.end());
    if body.width() < MIN_CLIP_W || body.height() < 12.0 {
        return;
    }
    let painter = top.with_clip_rect(lane.shown.expand(4.0).intersect(clip_rect));
    for edge in [FadeEdge::In, FadeEdge::Out] {
        if has_crossfade(tr, clip, edge) {
            continue;
        }
        let mine = held.filter(|d| d.clip == clip && d.edge == edge);
        if held.is_some() && mine.is_none() {
            continue;
        }
        let fade = mine.map_or_else(|| fade_of(tr, clip, edge).map_or(Tick::ZERO, |x| x.duration), |d| d.duration);
        let c = handle_center(lane, body, it, edge, fade);
        let label = if edge == FadeEdge::In { tl!("Fade in") } else { tl!("Fade out") };
        // each handle is a small area of its own above the Timeline: a press on it is the
        // handle's, and the rest of the clip stays the Timeline's
        let grab = grab_rect(c).intersect(clip_rect);
        if !grab.is_positive() {
            continue;
        }
        let r = egui::Area::new(base.with(("handle", clip.0, edge.id())))
            .order(Order::Foreground)
            .fixed_pos(grab.min)
            .constrain(false)
            .show(&ctx, |ui| ui.allocate_exact_size(grab.size(), Sense::drag()).1)
            .inner;
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
        app.auto.add_response(&format!("timeline.fadeHandle.{}.{}", clip.0, edge.id()), &r, label);
        let hot = r.hovered() || r.dragged();
        paint_handle(&painter, c, hot, &t);
        if hot {
            ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        if r.drag_started() {
            ctx.data_mut(|m| m.insert_temp(drag_id(), FadeDrag { clip, track, edge, duration: fade, begun: false }));
        }
        let Some(mut d) = ctx.data(|m| m.get_temp::<FadeDrag>(drag_id())).filter(|d| d.clip == clip && d.edge == edge) else { continue };
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if d.begun {
                let _ = app.session.execute("edit.undo", json!({}));
            }
            ctx.data_mut(|m| m.remove::<FadeDrag>(drag_id()));
            continue;
        }
        if r.dragged()
            && let Some(p) = pointer
        {
            let wanted = rate.snap_nearest(duration_at(lane, it, edge, p.x));
            if wanted != d.duration {
                let params = json!({"clip": clip.0, "edge": edge.id(), "duration": wanted.0, "merge": true, "begin": !d.begun});
                match app.session.execute("timeline.setFade", params) {
                    Ok(v) => {
                        d.duration = v["duration"].as_i64().map(Tick).unwrap_or(wanted);
                        d.begun = true;
                    }
                    Err(e) => app.ui.status = e.to_string(),
                }
            }
            let text = if d.duration > Tick::ZERO {
                tlf!("Fade {time}", time = filmcraft_time::format_time(d.duration, rate, false, filmcraft_time::TimeDisplay::Timecode, 48000))
            } else {
                tl!("No fade").to_string()
            };
            top.text(p + vec2(14.0, -14.0), egui::Align2::LEFT_BOTTOM, text, Tokens::ui(11.0), Color32::WHITE);
            ctx.data_mut(|m| m.insert_temp(drag_id(), d));
        }
        if r.drag_stopped() || !r.dragged() && !r.drag_started() {
            ctx.data_mut(|m| m.remove::<FadeDrag>(drag_id()));
        }
    }
}
