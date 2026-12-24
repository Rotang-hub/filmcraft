//! Fork: keyframes in the Properties panel of a graphic layer.
//!
//! - Every property that can change over time has a stopwatch before its name; while it has
//!   keyframes, the previous, add/remove and next keyframe buttons stand at its row's end.
//! - The panel's foot shows the layer's keyframes: a ruler that moves the playhead, and a lane for
//!   each property with keyframes, to pick, drag, delete and ease them (right-click) as in Effect
//!   Controls.
//! - With characters of a text layer picked, all of it acts on those characters: one word turns red
//!   and grows, the rest of the line stays. Characters are picked on the Program monitor (double
//!   click the text, drag over a word) or, once they have a style of their own, by their name in the
//!   panel's foot. They stay picked, framed on the monitor, while the playhead moves; clicking the
//!   clip, another layer or beside the text lets go of them.
//!
//! Keyframes made here ease in and out ([`SMOOTH`]).
//!
//! Automation ids: `graphics.prop.<param>.stopwatch|prevKeyframe|addKeyframe|nextKeyframe`,
//! `graphics.keyframes.ruler`, `graphics.keyframes.<layer|start-end>` (a name in the foot),
//! `graphics.keyframes.<layer|start-end>.<param>.keyframe.<media ticks>`,
//! `graphics.keyframes.menu.<clear|linear|bezier|…>`.

use std::cell::Cell;
use std::hash::{Hash, Hasher};

use craft::behavior::kurbo::BezPath;
use craft::behavior::{EditEvent, MarqueeSelect, Selection, SelectionChange};
use craft::theme::variant::Tone;
use craft::timeline::ui::keyframes::{AnimationToggle, KeyGroup};
use craft::timeline::ui::view::Overlay;
use craft::timeline::ui::{KeyframeId, KeyframeLane, KeyframeMark, KeyframeNavigator, RulerLook, TimelineRuler, TimelineView, TopStrip};
use craft::timeline::{FollowMode, TimeFormat, TimeRange};
use craft::ui::buttons::ToggleButton;
use craft::ui::canvas_controls::SelectionOutline;
use craft::ui::contract::{Bind, Pad, Props as _, Scroll, Show as _, ShowContainer as _};
use craft::ui::display::{Divider, Elide, Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::Stack;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::style::TypeRole;
use filmcraft_project::char_keys::{ANIMATABLE, params_in, runs_of};
use filmcraft_project::graphic_design::{CharStyle, StyleRun, adjust_runs};
use filmcraft_project::{Interpolation, Param};

use super::layer_identity::{current_layer_effect, current_layer_text};
use super::{ClipId, EffectInstance, FilmcraftApp, LayerView, Rect, Tick, TrackItem, Value, graphic, json, session, text_layout, text_of};
use crate::panels::effect_controls::keys::interpolation;
use crate::panels::effect_controls::timeline_time_of;
use crate::panels::effect_controls::zoom::KeyframeArea;

/// How a keyframe made in the panel runs into the next: an ease at both ends.
const SMOOTH: &str = "bezier";
/// The share of the panel's width that the names take beside the lanes.
const NAMES: f32 = 0.32;
/// The most of the panel's height that its foot takes; more lanes scroll.
const MOST_FOOT: f32 = 0.5;
/// With more styled ranges than this, only the animated ones (and the picked one) are named.
const MOST_NAMES: usize = 8;
/// The most characters of a range's name.
const NAME_CHARS: usize = 20;

/// The ways a keyframe runs into the next, with their command names.
const EASES: [(Interpolation, &str); 7] = [
    (Interpolation::Linear, "linear"),
    (Interpolation::Bezier, "bezier"),
    (Interpolation::AutoBezier, "autoBezier"),
    (Interpolation::ContinuousBezier, "continuousBezier"),
    (Interpolation::Hold, "hold"),
    (Interpolation::EaseIn, "easeIn"),
    (Interpolation::EaseOut, "easeOut"),
];

/// Characters `start..end` of a layer; `None` in its place stands for the whole layer.
type Chars = (usize, usize);

/// The panel's state between passes (`UiState::gfx_keys`), never saved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GfxKeys {
    /// The characters picked since their text session ended.
    picked: Option<Picked>,
    /// The selected keyframes.
    selected: Vec<KeyRef>,
    /// How far the keyframes being dragged have moved.
    drag: Tick,
    /// The height the foot took in the last pass, in each panel that shows it (Properties and
    /// Essential Graphics can stand side by side).
    feet: egui::IdMap<f32>,
}

#[derive(Clone, Debug, PartialEq)]
struct Picked {
    clip: u64,
    layer: usize,
    chars: Chars,
    /// The layer's text the characters are in.
    text: String,
}

/// A keyframe of a layer: whose, of which parameter, and its media time.
#[derive(Clone, Debug, PartialEq, Hash)]
struct KeyRef {
    chars: Option<Chars>,
    param: &'static str,
    time: Tick,
}

impl KeyRef {
    fn id(&self) -> KeyframeId {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.hash(&mut h);
        KeyframeId::new(h.finish())
    }
}

// ---------------------------------------------------------------------------------------------
// The characters picked
// ---------------------------------------------------------------------------------------------

/// The characters of `layer` that the panel edits: the text session's selection, or those still
/// picked after it.
pub(super) fn chars(app: &FilmcraftApp, clip: u64, layer: usize) -> Option<Chars> {
    if app.ui.gfx_edit.is_some() {
        return session::selection(app, clip, layer);
    }
    app.ui.gfx_keys.picked.as_ref().filter(|p| p.clip == clip && p.layer == layer).map(|p| p.chars)
}

/// Picks `chars` of `layer` (`None`: the whole layer) without a text session.
pub(super) fn pick(app: &mut FilmcraftApp, clip: u64, layer: usize, chars: Option<Chars>) {
    let text = current_layer_text(&app.session, clip, layer).map(str::to_owned);
    app.ui.gfx_keys.picked = chars.zip(text).map(|(chars, text)| Picked { clip, layer, chars, text });
}

/// Picks the characters `chars` that a text session had selected when another panel took the focus. All of a text is
/// its layer again, as a double click on a text selects all of it, unless its characters have keyframes.
pub(super) fn keep(app: &mut FilmcraftApp, clip: u64, layer: usize, chars: Option<Chars>) {
    let own = chars.filter(|&(start, end)| {
        let part = start > 0 || current_layer_text(&app.session, clip, layer).is_some_and(|t| t.chars().count() > end);
        let animated = |e| ANIMATABLE.iter().any(|id| !params_in(runs_of(e), (start, end), id).is_empty());
        part || current_layer_effect(&app.session, clip, layer).is_some_and(animated)
    });
    pick(app, clip, layer, own);
}

/// Lets go of the picked characters: the panel edits the whole layer again.
pub(crate) fn release(app: &mut FilmcraftApp) {
    app.ui.gfx_keys.picked = None;
}

/// Keeps the picked characters on their letters when the text changes, and lets go of them when the
/// panel shows another layer.
pub(super) fn follow(app: &mut FilmcraftApp, shown: Option<(u64, usize)>) {
    if shown.is_none() {
        app.ui.gfx_keys.feet.clear();
    }
    let Some(p) = app.ui.gfx_keys.picked.clone() else { return };
    let text = current_layer_text(&app.session, p.clip, p.layer);
    if shown != Some((p.clip, p.layer)) || text.is_none() {
        return release(app);
    }
    let Some(text) = text.filter(|t| *t != p.text).map(str::to_owned) else { return };
    // any style marks the characters; the edit moves it as it moves a real one
    let mark = StyleRun { start: p.chars.0, end: p.chars.1, style: CharStyle { underline: Some(true), ..Default::default() } };
    let moved = adjust_runs(&p.text, &text, &[mark]);
    app.ui.gfx_keys.picked = moved.first().map(|r| Picked { chars: (r.start, r.end), text, ..p });
}

/// Frames the picked characters on the Program monitor, where no text session shows them selected.
pub(super) fn frame_picked(app: &FilmcraftApp, ui: &mut egui::Ui, views: &[LayerView], rect: Rect) {
    let Some(p) = app.ui.gfx_keys.picked.as_ref().filter(|_| app.ui.gfx_edit.is_none() && !app.playback.playing) else { return };
    let Some(view) = views.iter().find(|v| v.clip.0 == p.clip && v.layer == p.layer) else { return };
    let Some(text) = text_of(&view.spec).filter(|t| !t.vertical) else { return };
    let byte = |at: usize| text.text.char_indices().nth(at).map_or(text.text.len(), |(i, _)| i);
    let paths: Vec<BezPath> = text_layout(text)
        .selection_rects(byte(p.chars.0), byte(p.chars.1))
        .into_iter()
        .map(|r| {
            let mut path = BezPath::new();
            for (i, (x, y)) in [(r[0], r[1]), (r[2], r[1]), (r[2], r[3]), (r[0], r[3])].into_iter().enumerate() {
                let at = super::canvas::sp(&view.to_screen, x, y);
                let at = craft::behavior::kurbo::Point::new(f64::from(at.x), f64::from(at.y));
                if i == 0 { path.move_to(at) } else { path.line_to(at) }
            }
            path.close_path();
            path
        })
        .collect();
    if !paths.is_empty() {
        let _ = SelectionOutline::dashed(name_of(&p.text, p.chars), &paths).color(Tone::Accent).show_at(ui, rect);
    }
}

/// The characters `chars` of `text`, as the panel names them.
fn name_of(text: &str, (a, b): Chars) -> String {
    let mut name: String = text.chars().skip(a).take((b - a).min(NAME_CHARS)).map(|c| if c.is_control() { ' ' } else { c }).collect();
    if b - a > NAME_CHARS {
        name.push('…');
    }
    if name.trim().is_empty() { "␣".into() } else { name.trim().to_owned() }
}

// ---------------------------------------------------------------------------------------------
// A property's row
// ---------------------------------------------------------------------------------------------

/// What the panel's keyframe controls act on: a layer, or characters of it.
#[derive(Clone, Copy)]
pub(super) struct Target<'a> {
    pub clip: ClipId,
    pub layer: usize,
    /// The layer's index in the clip's effect list.
    pub eidx: usize,
    pub e: &'a EffectInstance,
    /// Media time of the playhead, inside the clip.
    pub mt: Tick,
    pub chars: Option<Chars>,
}

/// A keyframe control of a property's row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Press {
    Stopwatch,
    /// Add a keyframe at the playhead, or remove the one there.
    Diamond,
    Previous,
    Next,
}

impl<'a> Target<'a> {
    /// The characters whose own `param` the controls change; `None` for the layer's.
    fn chars_of(&self, param: &str) -> Option<Chars> {
        self.chars.filter(|_| super::properties::char_style_key(param).is_some())
    }

    /// The keyframes the controls of `params` show and change.
    fn animated(&self, params: &[&str]) -> Vec<&'a Param> {
        params
            .iter()
            .flat_map(|id| match self.chars_of(id) {
                Some(chars) => params_in(runs_of(self.e), chars, id),
                None => self.e.params.get(*id).filter(|p| p.is_animated()).into_iter().collect(),
            })
            .collect()
    }

    /// Whether `params` have keyframes, for the stopwatch; `None` when none of them can.
    fn stopwatch(&self, params: &[&str]) -> Option<bool> {
        let can = |id: &&str| match self.chars_of(id) {
            Some(_) => ANIMATABLE.contains(id),
            None => self.e.def().and_then(|d| d.param(id)).is_some_and(|d| d.animatable),
        };
        params.iter().any(can).then(|| !self.animated(params).is_empty())
    }

    /// The row of `params` labelled `label`: their stopwatch before the label, and the keyframe
    /// buttons at the row's end once they have keyframes. A press sets `press`.
    pub(super) fn field<'f>(&self, label: &str, params: &[&str], press: &'f Cell<Option<Press>>) -> Field<'f> {
        let field = Field::new(label.to_owned());
        let (Some(on), Some(first)) = (self.stopwatch(params), params.first()) else { return field };
        let key = format!("graphics.prop.{first}");
        let stopwatch = format!("{key}.stopwatch");
        let field = field.leading(move |ui, _| {
            let out = AnimationToggle::new(Bind::given(on)).automation_key(stopwatch.clone()).show(ui);
            if out.value().is_some_and(|value| *value != on) {
                press.set(Some(Press::Stopwatch));
            }
        });
        if !on {
            return field;
        }
        let (mt, label) = (self.mt, label.to_owned());
        let times = |test: fn(Tick, Tick) -> bool| self.animated(params).iter().flat_map(|p| &p.keyframes).any(|k| test(k.time, mt));
        let (before, after, here) = (times(|k, mt| k < mt), times(|k, mt| k > mt), times(|k, mt| k == mt));
        field.trailing(move |ui, _| {
            let out = KeyframeNavigator::new(label.clone(), before, after, here).automation_key(key.clone()).show(ui);
            for (pressed, what) in [(out.previous, Press::Previous), (out.toggle, Press::Diamond), (out.next, Press::Next)] {
                if pressed {
                    press.set(Some(what));
                }
            }
        })
    }
}

/// Carries out `press` of the row of `params`.
pub(super) fn run(app: &mut FilmcraftApp, at: &Target<'_>, it: &TrackItem, params: &[&str], press: Press) {
    let shown = at.animated(params);
    let times = || shown.iter().flat_map(|p| &p.keyframes).map(|k| k.time);
    let seek = match press {
        Press::Previous => times().filter(|t| *t < at.mt).max(),
        Press::Next => times().filter(|t| *t > at.mt).min(),
        _ => None,
    };
    if let Some(time) = seek {
        return seek_to(app, it, time);
    }
    let on = shown.is_empty();
    let here = |p: &Param| p.keyframes.iter().any(|k| k.time == at.mt);
    if let Some((start, end)) = params.first().and_then(|id| at.chars_of(id)) {
        let mut p = json!({"clip": at.clip.0, "layer": at.layer, "start": start, "end": end, "props": params, "interp": SMOOTH});
        let command = if press == Press::Stopwatch {
            p["on"] = json!(on);
            "graphics.charAnimation"
        } else {
            "graphics.charKeyframe"
        };
        return group(app, "Toggle Animation", vec![(command, p)]);
    }
    let own = |id: &&&str| at.e.params.get(**id).filter(|p| p.is_animated());
    let one = |id: &str, interp: &str| json!({"clip": at.clip.0, "effect": at.eidx, "param": id, "interp": interp});
    if press == Press::Stopwatch {
        // what a row of two shows: on while one of them has keyframes, so off takes them from both
        let calls = params.iter().filter(|id| own(id).is_some() != on).map(|id| ("effects.toggleAnimation", one(id, SMOOTH))).collect();
        return group(app, "Toggle Animation", calls);
    }
    let remove = shown.iter().any(|p| here(p));
    let calls = params.iter().filter_map(|id| own(&id).filter(|p| !remove || here(p)).map(|p| ("effects.addKeyframe", one(id, ease_name(p, at.mt))))).collect();
    group(app, "Add/Remove Keyframe", calls);
}

/// The ease of the keyframes around `t`, for one added there.
fn ease_name(p: &Param, t: Tick) -> &'static str {
    let near = p.keyframes.iter().rev().find(|k| k.time <= t).or(p.keyframes.first());
    near.and_then(|k| EASES.iter().find(|e| e.0 == k.interp)).map_or(SMOOTH, |e| e.1)
}

/// Runs `calls` as one undo step.
fn group(app: &mut FilmcraftApp, label: &str, calls: Vec<(&'static str, Value)>) {
    let done = app.session.edit_group(label, |s| {
        for (command, params) in calls {
            s.execute(command, params)?;
        }
        Ok(())
    });
    if let Err(error) = done {
        app.ui.status = error.to_string();
    }
}

fn seek_to(app: &mut FilmcraftApp, it: &TrackItem, media: Tick) {
    app.stop_for_scrub();
    if let Err(error) = app.session.execute("playhead.set", json!({"time": timeline_time_of(it, media).0})) {
        app.ui.status = error.to_string();
    }
}

// ---------------------------------------------------------------------------------------------
// The panel's foot
// ---------------------------------------------------------------------------------------------

/// The keyframes of one parameter of the layer, or of some characters.
struct Lane {
    param: &'static str,
    keys: Vec<(KeyRef, Interpolation)>,
    marks: Vec<KeyframeMark>,
}

/// The whole layer or a range of characters, with its animated properties.
struct Group {
    chars: Option<Chars>,
    name: String,
    lanes: Vec<Lane>,
}

impl Group {
    fn key(&self) -> String {
        self.chars.map_or_else(|| "graphics.keyframes.layer".into(), |(a, b)| format!("graphics.keyframes.{a}-{b}"))
    }
}

fn lane(it: &TrackItem, chars: Option<Chars>, param: &'static str, params: &[&Param]) -> Option<Lane> {
    let mut keys: Vec<(KeyRef, Interpolation)> = params.iter().flat_map(|p| &p.keyframes).map(|k| (KeyRef { chars, param, time: k.time }, k.interp)).collect();
    keys.sort_by_key(|k| k.0.time);
    keys.dedup_by_key(|k| k.0.time);
    let mark = |(k, i): &(KeyRef, Interpolation)| KeyframeMark::new(k.id(), timeline_time_of(it, k.time), interpolation(*i)).key(k.time.0.to_string());
    let marks = keys.iter().map(mark).collect();
    (!keys.is_empty()).then_some(Lane { param, keys, marks })
}

/// The layer, then every range of characters with a style of its own; the picked characters stand
/// for the ranges inside them.
fn groups(at: &Target<'_>, it: &TrackItem) -> Vec<Group> {
    let defs = at.e.def().map(|d| d.params.as_slice()).unwrap_or_default();
    let own = |id: &'static str| lane(it, None, id, &at.e.params.get(id).into_iter().collect::<Vec<_>>());
    let mut out = vec![Group { chars: None, name: tl!("Whole layer").to_owned(), lanes: defs.iter().filter_map(|d| own(d.id)).collect() }];
    let inside = |(a, b): Chars| at.chars.is_some_and(|(x, y)| x <= a && b <= y);
    let mut ranges: Vec<Chars> = runs_of(at.e).iter().map(|r| (r.start, r.end)).filter(|r| !inside(*r)).chain(at.chars).collect();
    ranges.sort_unstable();
    let text = match at.e.params.get("text").map(|p| p.value_at(at.mt)) {
        Some(filmcraft_project::ParamValue::Text(t)) if at.e.effect == graphic::TEXT_LAYER => t,
        _ => return out,
    };
    let many = ranges.len() > MOST_NAMES;
    out.extend(ranges.into_iter().map(|chars| Group {
        chars: Some(chars),
        name: name_of(&text, chars),
        lanes: ANIMATABLE.into_iter().filter_map(|id| lane(it, Some(chars), id, &params_in(runs_of(at.e), chars, id))).collect(),
    }));
    out.retain(|g| !many || g.chars.is_none() || g.chars == at.chars || !g.lanes.is_empty());
    out
}

/// What the foot's controls reported in a pass.
#[derive(Default)]
struct Events {
    playhead: Option<Tick>,
    pick: Option<Option<Chars>>,
    delta: Option<EditEvent<Tick>>,
    select: Option<SelectionChange<KeyframeId>>,
    clicked: Option<KeyframeId>,
    delete: bool,
    menu: Option<(KeyframeId, egui::Response)>,
    marquee: Option<MarqueeSelect<KeyframeId>>,
    swept: bool,
    places: Vec<(KeyframeId, Rect)>,
}

/// The body and the foot of `panel`, shown in `ui`; the foot is as high as it was in the last pass.
pub(super) fn split(app: &FilmcraftApp, ui: &egui::Ui, panel: Rect) -> (Rect, Rect) {
    let foot = app.ui.gfx_keys.feet.get(&ui.scope_id()).copied().unwrap_or(0.0);
    panel.split_top_bottom_at_y(panel.bottom() - foot.min(panel.height() * MOST_FOOT))
}

/// Shows the layer's keyframes in `rect`, the foot of `panel`.
pub(super) fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, (panel, rect): (Rect, Rect), at: &Target<'_>, it: &TrackItem) {
    let host = ui.scope_id();
    // laid out in the most height it may take, so the height it comes to is its content's; drawn in what it has
    let room = Rect::from_min_size(rect.min, egui::vec2(rect.width(), panel.height() * MOST_FOOT));
    let mut foot = ui.new_child(egui::UiBuilder::new().max_rect(room).id_salt("gfx-keyframes"));
    foot.set_clip_rect(rect.intersect(ui.clip_rect()));
    let ui = &mut foot;
    let groups = groups(at, it);
    let keys = || groups.iter().flat_map(|g| &g.lanes).flat_map(|l| &l.keys);
    app.ui.gfx_keys.selected.retain(|k| keys().any(|(x, _)| x == k));
    let find = |id: KeyframeId| keys().find(|(k, _)| k.id() == id);
    let mut events = Events::default();
    let animated = keys().next().is_some();
    let mut taken = 0.0;
    // shown at its room, so that more lanes than fit scroll in it whatever scrolls around the panel
    Stack::new().show_at(ui, room, |ui, _| {
        let content = Stack::new().pad(Pad::Regular).fill_width().show(ui, |ui, _| {
            Divider::horizontal().show(ui);
            if animated || groups.len() > 1 {
                view(app, ui, at, it, &groups, &mut events);
            } else {
                title(ui);
            }
            if !animated {
                let hint =
                    if at.chars.is_some() { tl!("Press a stopwatch to animate the selected characters") } else { tl!("Press a stopwatch to add keyframes") };
                Text::new(hint).shade(Shade::Faint).show(ui);
            }
        });
        taken = content.output.rect.height();
    });
    // a pass that only measures lays nothing out, nor does a foot without room yet: a line gives it some
    let last = app.ui.gfx_keys.feet.get(&host).copied();
    let height = if taken > 0.0 { taken } else { last.unwrap_or_else(|| ui.text_style_height(&egui::TextStyle::Body)) };
    if last != Some(height) {
        app.ui.gfx_keys.feet.insert(host, height);
        ui.ctx().request_repaint();
    }
    apply(app, ui, at, it, &find, events);
}

fn title(ui: &mut egui::Ui) {
    Text::new(tl!("Keyframes")).role(TypeRole::BodyStrong).elide(Elide::End).show(ui);
}

/// The ruler and the lanes, over the clip's length or the part of it zoomed to.
fn view(app: &mut FilmcraftApp, ui: &mut egui::Ui, at: &Target<'_>, it: &TrackItem, groups: &[Group], events: &mut Events) {
    let Some(settings) = app.session.active_sequence().map(|q| q.settings.clone()) else { return };
    let rate = settings.frame_rate.sane();
    let format = TimeFormat::timecode(rate).drop_frame(settings.drop_frame);
    let names = (ui.available_width() * NAMES).round();
    let area = KeyframeArea::new(at.clip, TimeRange::new(it.start, Tick(it.duration.0.max(1))), ui.available_width() - names);
    let before = area.view(app);
    let mut shown = before;
    let playhead = app.session.playhead();
    let line = area.playhead(playhead);
    let selected: Vec<KeyframeId> = app.ui.gfx_keys.selected.iter().map(KeyRef::id).collect();
    let selection = Selection::new(selected.clone(), selected.last().copied(), selected.first().copied());
    // the last frame shown is as far as a keyframe goes
    let bounds = TimeRange::from_bounds(it.start, (it.end() - rate.frame_duration()).max(it.start));
    let mut together = KeyGroup::new(&selection, playhead);
    for lane in groups.iter().flat_map(|g| &g.lanes) {
        together.lane(&lane.marks, Some(bounds));
    }
    let together = together.shown(app.ui.gfx_keys.drag);
    let overlay = Overlay::default();
    TimelineView::new(tl!("Keyframes"), Bind::bound(&mut shown), format, it.end())
        .strip()
        .bar()
        .fit_origin(it.start)
        .bar_keys("graphics.keyframes.zoomBar", "graphics.keyframes.zoomBar.track")
        .follow(FollowMode::None, false, line)
        .header_extent(names)
        .overlay(&overlay)
        .show(ui, |ui, _| {
            let mut lanes = Rect::NOTHING;
            let strip = TopStrip::new(names).show(ui, |ui, _| {
                Stack::new().fill_width().show(ui, |ui, _| title(ui));
                Stack::new().fill_width().show(ui, |ui, _| {
                    let ruler = TimelineRuler::new(tl!("Time ruler"), Bind::given(playhead)).look(RulerLook::Lane).automation_key("graphics.keyframes.ruler");
                    for event in &ruler.show(ui).playhead.events {
                        events.playhead = event.value().copied().or(events.playhead);
                    }
                });
            });
            lanes = lanes.union(strip.output.rect);
            let rows = Stack::new().fill_width().scroll(Scroll::vertical()).show(ui, |ui, _| {
                for g in groups {
                    if groups.len() > 1 {
                        let here = g.chars == at.chars;
                        let name = ToggleButton::new(g.name.clone(), Bind::given(here)).size(craft::theme::ControlSize::Sm).automation_key(g.key()).show(ui);
                        if name.edit.value().is_some() {
                            events.pick = Some(g.chars);
                        }
                    }
                    for lane in &g.lanes {
                        let indent = if groups.len() > 1 { 2 } else { 0 };
                        lane_row(ui, at, g, lane, (names, indent), (&selection, &together), events);
                    }
                }
            });
            lanes = lanes.union(rows.output.rect);
            if let Some(sweep) = events.marquee.take() {
                events.select = together.resolve(&sweep, std::mem::take(&mut events.places)).or(events.select.take());
                overlay.marquee((!events.swept).then(|| sweep.rect()));
            }
            overlay.panes(lanes, lanes.left() + names);
        });
    area.keep(app, before, shown);
}

/// One property's name and its lane.
fn lane_row(
    ui: &mut egui::Ui,
    at: &Target<'_>,
    g: &Group,
    lane: &Lane,
    (names, indent): (f32, u8),
    (selection, together): (&Selection<KeyframeId>, &KeyGroup<'_>),
    events: &mut Events,
) {
    let label = at.e.def().and_then(|d| d.param(lane.param)).map_or(lane.param, |d| crate::i18n::t(d.label)).to_owned();
    TopStrip::new(names).show(ui, |ui, _| {
        Stack::new().fill_width().indent(indent).show(ui, |ui, _| {
            Text::new(label.clone()).role(TypeRole::Label).elide(Elide::End).show(ui);
        });
        let key = format!("{}.{}", g.key(), lane.param);
        let out = KeyframeLane::new(label.clone(), &lane.marks, selection).group(together).automation_key(format!("{key}.lane")).parts_key(key).show(ui);
        if let Some(delta) = out.delta {
            events.delta = Some(delta);
        }
        events.select = events.select.take().or(out.select);
        events.clicked = events.clicked.or(out.clicked);
        events.delete |= out.delete;
        if let Some(id) = out.context_held {
            events.menu = Some((id, out.response));
        }
        events.marquee = events.marquee.take().or(out.marquee);
        events.swept |= out.marquee_ended;
        events.places.extend(out.places);
    });
}

/// Carries out what the foot's controls reported.
fn apply<'k>(
    app: &mut FilmcraftApp,
    ui: &mut egui::Ui,
    at: &Target<'_>,
    it: &TrackItem,
    find: &impl Fn(KeyframeId) -> Option<&'k (KeyRef, Interpolation)>,
    events: Events,
) {
    let (clip, layer) = (at.clip.0, at.layer);
    if let Some(time) = events.playhead {
        app.stop_for_scrub();
        app.session.set_playhead(time);
    }
    if let Some(chars) = events.pick {
        session::end(app);
        pick(app, clip, layer, chars);
    }
    if let Some(change) = &events.select {
        let selected = &mut app.ui.gfx_keys.selected;
        match change {
            SelectionChange::Set(ids) => *selected = ids.iter().filter_map(|id| find(*id)).map(|k| k.0.clone()).collect(),
            SelectionChange::Toggle(id) => {
                if let Some((key, _)) = find(*id) {
                    match selected.iter().position(|k| k == key) {
                        Some(i) => drop(selected.remove(i)),
                        None => selected.push(key.clone()),
                    }
                }
            }
            SelectionChange::Clear => selected.clear(),
            _ => {}
        }
    }
    // a click on a keyframe goes to it, and its row above shows the value there
    if let Some((key, _)) = events.clicked.and_then(find) {
        if key.chars != at.chars {
            session::end(app);
            pick(app, clip, layer, key.chars);
        }
        seek_to(app, it, key.time);
    }
    if events.delete {
        let gone = std::mem::take(&mut app.ui.gfx_keys.selected);
        on_keys(app, at, &gone, "Delete Keyframes", ("effects.deleteKeyframes", "graphics.deleteCharKeyframes"), &json!({}));
    }
    match events.delta {
        Some(EditEvent::Update { value, .. }) => app.ui.gfx_keys.drag = value,
        Some(EditEvent::Commit { after, .. }) => {
            app.ui.gfx_keys.drag = Tick::ZERO;
            // Alt held at the drop copies the keyframes, as in Effect Controls
            let copy = ui.input(|i| i.modifiers.alt);
            move_keys(app, at, it, after, copy);
        }
        Some(EditEvent::Set { after, .. }) => move_keys(app, at, it, after, false),
        Some(EditEvent::Cancel { .. }) => app.ui.gfx_keys.drag = Tick::ZERO,
        _ => {}
    }
    if let Some((id, opener)) = &events.menu
        && let Some((key, ease)) = find(*id)
    {
        key_menu(app, ui, at, opener, key, *ease);
    }
}

fn move_keys(app: &mut FilmcraftApp, at: &Target<'_>, it: &TrackItem, delta: Tick, copy: bool) {
    let mut keys = app.ui.gfx_keys.selected.clone();
    if delta == Tick::ZERO || keys.is_empty() {
        return;
    }
    let label = if copy { "Copy Keyframes" } else { "Move Keyframes" };
    if !on_keys(app, at, &keys, label, ("effects.moveKeyframes", "graphics.moveCharKeyframes"), &json!({"delta": delta.0, "copy": copy})) {
        return;
    }
    // the moved keyframes stay selected
    let media = Tick((delta.0 as f64 * it.speed.abs() * if it.reverse { -1.0 } else { 1.0 }).round() as i64);
    keys.iter_mut().for_each(|k| k.time += media);
    app.ui.gfx_keys.selected = keys;
}

/// Runs a keyframe command on `keys` as one undo step: `commands.0` for the layer's own keyframes and `commands.1` for
/// each range of characters, with `more` parameters.
fn on_keys(app: &mut FilmcraftApp, at: &Target<'_>, keys: &[KeyRef], label: &str, commands: (&'static str, &'static str), more: &Value) -> bool {
    let mut ranges: Vec<Option<Chars>> = Vec::new();
    for k in keys {
        if !ranges.contains(&k.chars) {
            ranges.push(k.chars);
        }
    }
    let calls = ranges.into_iter().map(|chars| {
        let mine = keys.iter().filter(|k| k.chars == chars);
        let (command, mut p) = match chars {
            None => {
                let list: Vec<Value> = mine.map(|k| json!({"clip": at.clip.0, "effect": at.eidx, "param": k.param, "time": k.time.0})).collect();
                (commands.0, json!({"keyframes": list}))
            }
            Some((start, end)) => {
                let list: Vec<Value> = mine.map(|k| json!({"prop": k.param, "time": k.time.0})).collect();
                (commands.1, json!({"clip": at.clip.0, "layer": at.layer, "start": start, "end": end, "keyframes": list}))
            }
        };
        if let (Some(p), Some(more)) = (p.as_object_mut(), more.as_object()) {
            p.extend(more.clone());
        }
        (command, p)
    });
    let calls: Vec<(&'static str, Value)> = calls.collect();
    let undo = app.session.history.undo.len();
    group(app, label, calls);
    app.session.history.undo.len() != undo || keys.is_empty()
}

/// The menu of a keyframe: a selected one stands for all that are selected.
fn key_menu(app: &mut FilmcraftApp, ui: &mut egui::Ui, at: &Target<'_>, opener: &egui::Response, key: &KeyRef, ease: Interpolation) {
    let keys = if app.ui.gfx_keys.selected.contains(key) { app.ui.gfx_keys.selected.clone() } else { vec![key.clone()] };
    Menu::context(tl!("Keyframe"), opener).show(ui, |ui, _| {
        if MenuItem::new(tl!("Clear")).automation_key("graphics.keyframes.menu.clear").show(ui).ran {
            on_keys(app, at, &keys, "Delete Keyframes", ("effects.deleteKeyframes", "graphics.deleteCharKeyframes"), &json!({}));
        }
        Divider::horizontal().show(ui);
        for (kind, name) in EASES {
            if kind == Interpolation::EaseIn {
                Divider::horizontal().show(ui);
            }
            let label = crate::i18n::t(kind.label()).to_owned();
            if MenuItem::new(label).automation_key(format!("graphics.keyframes.menu.{name}")).check(ease == kind).show(ui).ran {
                let more = json!({"interpolation": name});
                on_keys(app, at, &keys, "Keyframe Interpolation", ("effects.setInterpolation", "graphics.setCharInterpolation"), &more);
            }
        }
    });
}
