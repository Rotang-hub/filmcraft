//! Fork feature: keyframes in the Properties panel of a caption. One word is selected on the
//! Program monitor, the stopwatches of Font Size and Fill start its keyframes, the playhead moves on
//! the timeline, and the new size and colour make the next ones; the panel's foot shows, moves and
//! deletes them.
//!
//! With `FILMCRAFT_UI_SHOTS=<dir>` the window is also written there as PNGs for review.

use crate::support::{Drive, Launch, driver, egui_rect, harness, pointer_drag, reveal_in_panel, save_shot, with_shots};
use filmcraft_engine::Session;
use filmcraft_geom::Vec2;
use filmcraft_project::char_keys::{params_in, runs_of};
use filmcraft_project::graphic::{LayerContent, TEXT_LAYER};
use filmcraft_project::graphic_design::char_style_at;
use filmcraft_project::{CharStyle, ClipId, EffectInstance, Interpolation, TrackItem};
use filmcraft_render::graphic_clip::text_layout;
use filmcraft_time::Tick;
use filmcraft_ui_egui::panels::graphics::visible_layers;
use serde_json::{Value, json};

driver!(Driver);

const TEXT: &str = "I built a wooden house today";
/// "wooden"
const WORD: (usize, usize) = (10, 16);

impl Driver {
    /// A 4 s caption on a 60 fps sequence, selected, in the layout captions are edited in; frames
    /// 1/60 s apart, as on a display (a double click has to be quick).
    fn caption() -> (Self, u64) {
        let mut s = Session::default();
        s.execute("file.newSequence", json!({"name": "S", "width": 1920, "height": 1080, "fps": 60})).unwrap();
        let r = s.execute("graphics.newText", json!({"text": TEXT, "time": 0, "seconds": 4, "size": 90, "position": [300, 800]})).unwrap();
        let clip = r["clip"].as_u64().unwrap();
        let b = with_shots(harness().with_size(egui::vec2(1920.0, 1200.0)).with_max_steps(10_000)).with_step_dt(1.0 / 60.0);
        let mut d = Self::open(s, b);
        d.ok("ui.set", json!({"workspace": "Captions and Graphics", "tool": "Selection"}));
        d.menu("window.panel.Properties");
        d.exec("timeline.select", json!({"clips": [clip]}));
        d.exec("graphics.selectLayer", json!({"clip": clip, "layers": [0]}));
        d.frames(6);
        (d, clip)
    }

    fn layer(&self, clip: u64) -> (EffectInstance, TrackItem) {
        let q = self.harness.state().session.active_sequence().unwrap();
        let it = q.find_item(ClipId(clip)).expect("the caption").1;
        (it.effects.iter().find(|e| e.effect == TEXT_LAYER).unwrap().clone(), it.clone())
    }

    /// The style drawn for character `at` at `seconds`.
    fn drawn(&self, clip: u64, at: usize, seconds: f64) -> CharStyle {
        let (e, it) = self.layer(clip);
        char_style_at(runs_of(&e), at).at(it.effect_time_at(Tick::from_seconds_f64(seconds)))
    }

    /// The keyframe times of the word's `param`, in frames.
    fn frames_of(&self, clip: u64, param: &str) -> Vec<i64> {
        let (e, _) = self.layer(clip);
        let rate = self.harness.state().session.sequence_rate();
        params_in(runs_of(&e), WORD, param).first().map(|p| p.keyframes.iter().map(|k| rate.frame_at(k.time)).collect()).unwrap_or_default()
    }

    /// Where the caret before character `at` stands on the Program monitor.
    fn caret(&mut self, at: usize) -> Value {
        let pic = egui_rect(self.expect_rect("program.picture"));
        let views = visible_layers(self.harness.state(), pic, (1920, 1080));
        let v = views.first().expect("the caption's layer");
        let LayerContent::Text(t) = &v.spec.content else { panic!("a text layer") };
        let layout = text_layout(t);
        let line = &layout.lines[0];
        let x = layout.caret(t.text.char_indices().nth(at).map_or(t.text.len(), |(i, _)| i)).0;
        let p = v.to_screen.apply(Vec2::new(f64::from(x), f64::from(line.baseline - line.ascent * 0.4)));
        json!({"x": p.x, "y": p.y})
    }

    /// Clicks the timeline's ruler over frame `frame` of the caption.
    fn seek(&mut self, clip: u64, frame: i64) {
        let (c, ruler) = (self.expect_rect(&format!("timeline.clip.{clip}")), self.expect_rect("timeline.ruler"));
        let rate = self.harness.state().session.sequence_rate();
        // the caption starts at 0, at the left end of the lanes
        let x = c[0] + (rate.tick_of(frame).seconds() + 0.005) * self.harness.state().ui.timeline.time.points_per_second;
        self.ok("ui.click", json!({"x": x, "y": ruler[1] + ruler[3] * 0.7}));
        self.frames(3);
        assert_eq!(rate.frame_at(self.harness.state().session.playhead()), frame, "the ruler moved the playhead");
    }

    /// Gives the word a size and a colour at 1 s and others at 2 s; the playhead ends at 3 s.
    fn animate_word(&mut self, clip: u64) {
        let word = json!({"clip": clip, "start": WORD.0, "end": WORD.1});
        let with = |more: Value| {
            let mut p = word.clone();
            p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            p
        };
        self.exec("playhead.set", json!({"seconds": 1}));
        self.exec("graphics.charAnimation", with(json!({"props": ["size", "fill_color"], "interp": "bezier"})));
        self.exec("playhead.set", json!({"seconds": 2}));
        self.exec("graphics.setCharStyle", with(json!({"style": {"size": 120, "color": "#ff0000"}})));
        self.exec("playhead.set", json!({"seconds": 3}));
        self.frames(4);
    }

    fn press(&mut self, id: &str) {
        reveal_in_panel(self, id);
        self.click(id);
        self.frames(3);
    }

    /// Types `value` into the number `id` of the panel.
    fn number(&mut self, id: &str, value: &str) {
        reveal_in_panel(self, id);
        let r = self.expect_rect(id);
        self.ok("ui.click", json!({"x": r[0] + r[2] / 2.0, "y": r[1] + r[3] / 2.0}));
        self.frames(2);
        self.ok("ui.key", json!({"key": "Cmd+A"}));
        self.ok("ui.type", json!({"text": value}));
        self.ok("ui.key", json!({"key": "Enter"}));
        self.frames(3);
    }

    fn shot(&mut self, name: &str) {
        save_shot(self, 30, &format!("{name}.png"));
    }

    /// Selects the word on the monitor as a user does: a double click on the text, a drag over it.
    fn select_word(&mut self) {
        let mut at = self.caret(3);
        at["count"] = json!(2);
        self.ok("ui.click", at);
        self.frames(4);
        let (from, to) = (self.caret(WORD.0), self.caret(WORD.1));
        self.ok("ui.drag", json!({"from": from, "to": to, "steps": 8}));
        self.frames(4);
        let edit = self.harness.state().ui.gfx_edit.clone().expect("the text is being edited");
        assert_eq!((edit.anchor.min(edit.caret), edit.anchor.max(edit.caret)), WORD, "the word is selected");
    }
}

/// The whole way a user takes, and what plays: the word grows and turns red, nothing else changes.
#[test]
fn a_word_grows_and_turns_red_from_the_properties_panel() {
    let (mut d, clip) = Driver::caption();
    d.shot("1-caption");
    d.seek(clip, 30);
    d.select_word();
    d.shot("2-word-selected");
    d.press("graphics.prop.size.stopwatch");
    d.press("graphics.prop.fill_color.stopwatch");
    assert_eq!((d.frames_of(clip, "size"), d.frames_of(clip, "fill_color")), (vec![30], vec![30]));
    d.shot("3-stopwatches");
    // the timeline takes the focus, so the text session ends; the word stays the one the panel edits
    d.seek(clip, 48);
    assert!(d.harness.state().ui.gfx_edit.is_none());
    // both rows in sight first: the wheel over a number just edited steps it
    reveal_in_panel(&mut d, "graphics.prop.fill_color");
    d.number("graphics.prop.size", "120");
    d.click("graphics.prop.fill_color");
    d.frames(3);
    let steps = d.harness.state().session.history.undo.len();
    let area = {
        use egui_kittest::kittest::Queryable as _;
        d.harness.get_by_label("Saturation and brightness").rect()
    };
    // a pure red: full saturation, full brightness
    pointer_drag(&mut d, area.lerp_inside(egui::vec2(0.3, 0.3)), area.right_top() + egui::vec2(-1.0, 1.0), 6);
    d.frames(3);
    d.shot("4-new-values");
    assert_eq!(d.harness.state().session.history.undo.len(), steps + 1, "a colour drag is one undo step");
    d.ok("ui.key", json!({"key": "Escape"}));
    d.frames(3);

    assert_eq!((d.frames_of(clip, "size"), d.frames_of(clip, "fill_color")), (vec![30, 48], vec![30, 48]));
    let sizes: Vec<f32> = [10, 30, 35, 39, 43, 48, 100].map(|f| d.drawn(clip, WORD.0, f as f64 / 60.0).size.unwrap()).to_vec();
    assert!(sizes[0] == 90.0 && sizes[1] == 90.0 && sizes[5] == 120.0 && sizes[6] == 120.0, "{sizes:?}");
    assert!(sizes[1..6].windows(2).all(|w| w[0] < w[1]), "{sizes:?}");
    let fill = |f: i64| d.drawn(clip, WORD.0, f as f64 / 60.0).fill.unwrap();
    assert_eq!(fill(30), [1.0; 4]);
    assert!(fill(48)[0] > 0.95 && fill(48)[1] < 0.05 && fill(39)[1] > 0.3 && fill(39)[1] < 0.7, "white, pink, red: {:?} {:?}", fill(39), fill(48));
    let (e, _) = d.layer(clip);
    assert_eq!(runs_of(&e).iter().map(|r| (r.start, r.end)).collect::<Vec<_>>(), vec![WORD], "only the word");
    assert!(!e.params["size"].is_animated() && !e.params["fill_color"].is_animated());
}

/// The foot's keyframes: a click goes to one, a drag moves it, Delete takes it away and leaves the
/// caption alone; a click on the clip lets go of the word.
#[test]
fn the_foot_moves_and_deletes_the_words_keyframes() {
    let (mut d, clip) = Driver::caption();
    d.animate_word(clip);
    d.shot("5-foot");
    let name = format!("graphics.keyframes.{}-{}", WORD.0, WORD.1);
    let key = |d: &mut Driver, param: &str, i: usize| {
        let (e, _) = d.layer(clip);
        let id = format!("{name}.{param}.keyframe.{}", params_in(runs_of(&e), WORD, param)[0].keyframes[i].time.0);
        egui_rect(d.expect_rect(&id)).center()
    };
    // a click on the second size keyframe: the playhead goes there, and the panel shows the word's size
    let second = key(&mut d, "size", 1);
    pointer_drag(&mut d, second, second, 1);
    d.frames(3);
    let rate = d.harness.state().session.sequence_rate();
    assert_eq!(rate.frame_at(d.harness.state().session.playhead()), 120);
    let shown = d.find_element("graphics.prop.size").unwrap().to_string();
    assert!(shown.contains("120"), "{shown}");
    d.shot("6-keyframe-clicked");
    // dragged a third of the way back
    let first = key(&mut d, "size", 0);
    pointer_drag(&mut d, second, second.lerp(first, 1.0 / 3.0), 6);
    d.frames(3);
    let moved = d.frames_of(clip, "size");
    assert!(moved[0] == 60 && (95..=105).contains(&moved[1]), "{moved:?}");
    assert_eq!(d.frames_of(clip, "fill_color"), vec![60, 120]);
    // a right click: the ease of the change after a keyframe
    let first = key(&mut d, "size", 0);
    d.ok("ui.click", json!({"x": first.x, "y": first.y, "button": "right"}));
    d.frames(3);
    d.shot("7-menu");
    d.click("graphics.keyframes.menu.hold");
    assert_eq!(d.drawn(clip, WORD.0, 1.5).size, Some(90.0), "held until the next keyframe");
    let second = key(&mut d, "size", 1);
    pointer_drag(&mut d, second, second, 1);
    d.ok("ui.key", json!({"key": "Delete"}));
    d.frames(3);
    assert_eq!(d.frames_of(clip, "size"), vec![60], "the keyframe is gone and the caption is not");
    // the last rows can still be reached above the foot, in both panels that show it
    for panel in ["EssentialGraphics", "Properties"] {
        d.ok("ui.panel.show", json!({"panel": panel}));
        d.frames(3);
        reveal_in_panel(&mut d, "graphics.prop.shadow");
        let (last, foot) = (d.expect_rect("graphics.prop.shadow"), d.expect_rect("graphics.keyframes.ruler"));
        assert!(last[1] + last[3] <= foot[1], "{panel}: {last:?} above {foot:?}");
    }
    // one click on the caption: the panel edits all of it
    d.ok("ui.click", json!({"id": format!("timeline.clip.{clip}")}));
    d.frames(3);
    d.exec("graphics.selectLayer", json!({"clip": clip, "layers": [0]}));
    d.number("graphics.prop.size", "70");
    let (e, _) = d.layer(clip);
    assert_eq!(e.params["size"].value.as_f64(), Some(70.0));
    // and its name in the foot picks the word again
    d.click(&name);
    d.frames(3);
    d.shot("8-named");
    d.number("graphics.prop.tracking", "50");
    let (e, _) = d.layer(clip);
    assert_eq!(e.params["tracking"].value.as_f64(), Some(0.0));
    assert_eq!(char_style_at(runs_of(&e), WORD.0).tracking, Some(50.0));
}

/// The stopwatches of the whole layer: keyframes that ease, the buttons at the row's end, and one
/// stopwatch for a stroke's colour and width.
#[test]
fn a_layers_own_properties_ease_between_keyframes() {
    let (mut d, clip) = Driver::caption();
    let keys = |d: &Driver, param: &str| {
        let (e, _) = d.layer(clip);
        let rate = d.harness.state().session.sequence_rate();
        e.params[param].keyframes.iter().map(|k| (rate.frame_at(k.time), k.interp)).collect::<Vec<_>>()
    };
    // a double click selects all of the text; from the timeline on the panel edits the layer, not every letter
    let mut at = d.caret(3);
    at["count"] = json!(2);
    d.ok("ui.click", at);
    d.frames(4);
    d.seek(clip, 60);
    d.number("graphics.prop.size", "80");
    let (e, _) = d.layer(clip);
    assert!(e.params["size"].value.as_f64() == Some(80.0) && runs_of(&e).is_empty(), "{:?}", runs_of(&e));
    d.press("graphics.prop.scale.stopwatch");
    // the end first, then where it starts
    d.seek(clip, 30);
    d.number("graphics.prop.scale", "50");
    assert_eq!(keys(&d, "scale"), [(30, Interpolation::Bezier), (60, Interpolation::Bezier)]);
    d.press("graphics.prop.scale.nextKeyframe");
    let rate = d.harness.state().session.sequence_rate();
    assert_eq!(rate.frame_at(d.harness.state().session.playhead()), 60);
    d.seek(clip, 45);
    let steps = d.harness.state().session.history.undo.len();
    d.press("graphics.prop.scale.addKeyframe");
    assert_eq!(keys(&d, "scale").len(), 3);
    d.press("graphics.prop.scale.addKeyframe");
    assert_eq!(keys(&d, "scale"), [(30, Interpolation::Bezier), (60, Interpolation::Bezier)]);
    assert_eq!(d.harness.state().session.history.undo.len(), steps + 2);
    d.press("graphics.prop.stroke_color.stopwatch");
    assert_eq!((keys(&d, "stroke_color").len(), keys(&d, "stroke_width").len()), (1, 1));
    assert_eq!(d.harness.state().session.history.undo.len(), steps + 3, "one step for both");
    d.shot("9-layer");
    d.press("graphics.prop.stroke_color.stopwatch");
    d.press("graphics.prop.scale.stopwatch");
    let (e, _) = d.layer(clip);
    assert!(!e.is_animated());
}
