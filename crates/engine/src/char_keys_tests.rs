use filmcraft_project::graphic_design::char_style_at;
use filmcraft_project::{CharStyle, ParamValue};
use filmcraft_time::TICKS_PER_SECOND;

use super::*;

const SEC: i64 = TICKS_PER_SECOND;

/// A 5 s caption "Night Drive" from second 2 of a new sequence, trimmed to start one second in,
/// so media time and timeline time differ.
fn session() -> (Session, ClipId) {
    let mut s = Session::default();
    s.execute("file.newSequence", json!({"name": "S", "width": 1920, "height": 1080, "fps": 60})).unwrap();
    let r = s.execute("graphics.newText", json!({"text": "Night Drive", "time": 2 * SEC, "seconds": 5, "size": 60})).unwrap();
    let clip = ClipId(r["clip"].as_u64().unwrap());
    s.execute("timeline.trim", json!({"clip": clip.0, "edge": "in", "delta": SEC})).unwrap();
    assert_eq!(layer(&s, clip).1.source_in, Tick(SEC));
    (s, clip)
}

fn layer(s: &Session, clip: ClipId) -> (EffectInstance, TrackItem) {
    let it = s.active_sequence().unwrap().find_item(clip).unwrap().1;
    (it.effects.iter().find(|e| e.effect == graphic::TEXT_LAYER).unwrap().clone(), it.clone())
}

fn at(s: &mut Session, seconds: f64) {
    s.execute("playhead.set", json!({"seconds": seconds})).unwrap();
}

/// The style drawn for "Drive" at timeline `seconds`.
fn drawn(s: &Session, clip: ClipId, seconds: f64) -> CharStyle {
    let (e, it) = layer(s, clip);
    let mt = it.effect_time_at(Tick::from_seconds_f64(seconds));
    char_style_at(runs_of(&e), 6).at(mt)
}

/// Keyframe times of "Drive"'s `prop` in timeline seconds.
fn times(s: &Session, clip: ClipId, prop: &str) -> Vec<f64> {
    let (e, it) = layer(s, clip);
    let keys = params_in(runs_of(&e), (6, 11), prop);
    keys.first().map(|p| p.keyframes.iter().map(|k| (it.start + (k.time - it.source_in)).seconds()).collect()).unwrap_or_default()
}

/// The Properties panel's way: stopwatch at the start, then new values a moment later.
fn animated() -> (Session, ClipId) {
    let (mut s, clip) = session();
    at(&mut s, 3.5);
    let word = json!({"clip": clip.0, "start": 6, "end": 11, "props": ["size", "fill_color"], "interp": "bezier"});
    assert_eq!(s.execute("graphics.charAnimation", word).unwrap()["on"], json!(true));
    at(&mut s, 4.0);
    s.execute("graphics.setCharStyle", json!({"clip": clip.0, "start": 6, "end": 11, "style": {"size": 80, "color": "#ff0000"}})).unwrap();
    (s, clip)
}

fn keys(s: &Session, clip: ClipId, prop: &str) -> Vec<Value> {
    let (e, _) = layer(s, clip);
    params_in(runs_of(&e), (6, 11), prop)[0].keyframes.iter().map(|k| json!({"prop": prop, "time": k.time.0})).collect()
}

#[test]
fn a_word_animates_between_two_playhead_positions() {
    let (s, clip) = animated();
    assert_eq!(times(&s, clip, "size"), [3.5, 4.0]);
    let sizes: Vec<f32> = [3.0, 3.5, 3.6, 3.75, 3.9, 4.0, 6.0].map(|t| drawn(&s, clip, t).size.unwrap()).to_vec();
    assert!(sizes[0] == 60.0 && sizes[1] == 60.0 && sizes[5] == 80.0 && sizes[6] == 80.0, "{sizes:?}");
    assert!(sizes[1..6].windows(2).all(|w| w[0] < w[1]), "{sizes:?}");
    assert_eq!(drawn(&s, clip, 4.0).fill, Some([1.0, 0.0, 0.0, 1.0]));
    // the other word and the layer keep their own look
    let (e, _) = layer(&s, clip);
    assert!(char_style_at(runs_of(&e), 0).is_empty());
    assert_eq!((e.params["size"].is_animated(), e.params["size"].value.clone()), (false, ParamValue::Float(60.0)));
}

#[test]
fn each_command_is_one_undo_step() {
    let (mut s, clip) = animated();
    at(&mut s, 3.75);
    let word = json!({"clip": clip.0, "start": 6, "end": 11});
    let with = |more: Value| {
        let mut p = word.clone();
        p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        p
    };
    let both = [keys(&s, clip, "size"), keys(&s, clip, "fill_color")].concat();
    for (cmd, params) in [
        ("graphics.charKeyframe", with(json!({"props": ["size", "color"]}))),
        ("graphics.moveCharKeyframes", with(json!({"keyframes": both, "delta": SEC / 4}))),
        ("graphics.deleteCharKeyframes", with(json!({"keyframes": both}))),
        ("graphics.setCharInterpolation", with(json!({"keyframes": both, "interpolation": "hold"}))),
        ("graphics.charAnimation", with(json!({"props": ["size", "color"]}))),
    ] {
        let (before, steps) = (layer(&s, clip).0, s.history.undo.len());
        s.execute(cmd, params).unwrap();
        assert_ne!(layer(&s, clip).0, before, "{cmd} changed something");
        assert_eq!(s.history.undo.len(), steps + 1, "{cmd}");
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(layer(&s, clip).0, before, "{cmd} undone");
    }
}

/// The diamond: adds a keyframe holding what shows there, and takes it away again.
#[test]
fn the_playhead_adds_and_removes_a_keyframe() {
    let (mut s, clip) = animated();
    let p = json!({"clip": clip.0, "start": 6, "end": 11, "props": ["size"]});
    at(&mut s, 3.6);
    let shown = drawn(&s, clip, 3.6).size;
    assert_eq!(s.execute("graphics.charKeyframe", p.clone()).unwrap()["added"], json!(true));
    assert_eq!(times(&s, clip, "size"), [3.5, 3.6, 4.0]);
    assert_eq!(drawn(&s, clip, 3.6).size, shown);
    let (e, _) = layer(&s, clip);
    assert!(params_in(runs_of(&e), (6, 11), "size")[0].keyframes.iter().all(|k| k.interp == Interpolation::Bezier), "a new keyframe eases like its neighbours");
    assert_eq!(s.execute("graphics.charKeyframe", p).unwrap()["added"], json!(false));
    assert_eq!((times(&s, clip, "size"), times(&s, clip, "fill_color")), (vec![3.5, 4.0], vec![3.5, 4.0]));
}

/// Keyframes moved together keep their distance, and stop at the clip's ends.
#[test]
fn keyframes_move_inside_the_clip() {
    let (mut s, clip) = animated();
    let word = |keys: &[Value], delta: i64, copy: bool| json!({"clip": clip.0, "start": 6, "end": 11, "keyframes": keys, "delta": delta, "copy": copy});
    let near = |a: Vec<f64>, b: &[f64]| assert!(a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6), "{a:?} {b:?}");
    let size = keys(&s, clip, "size");
    s.execute("graphics.moveCharKeyframes", word(&size, SEC / 2, false)).unwrap();
    near(times(&s, clip, "size"), &[4.0, 4.5]);
    near(times(&s, clip, "fill_color"), &[3.5, 4.0]);
    // far past the start: the first stops at the clip's first frame
    let size = keys(&s, clip, "size");
    s.execute("graphics.moveCharKeyframes", word(&size, -10 * SEC, false)).unwrap();
    near(times(&s, clip, "size"), &[3.0, 3.5]);
    // one key dragged onto the other takes its place
    let size = keys(&s, clip, "size");
    s.execute("graphics.moveCharKeyframes", word(&size[..1], SEC / 2, false)).unwrap();
    near(times(&s, clip, "size"), &[3.5]);
    assert_eq!(drawn(&s, clip, 5.0).size, Some(60.0));
    let size = keys(&s, clip, "size");
    s.execute("graphics.moveCharKeyframes", word(&size, SEC, true)).unwrap();
    near(times(&s, clip, "size"), &[3.5, 4.5]);
}

/// Cutting the caption, copying it and saving it as a template keep the animation where it was.
#[test]
fn keyframes_survive_cuts_copies_and_templates() {
    let (mut s, clip) = animated();
    let look = |s: &Session, clip: ClipId| [3.8, 4.5].map(|t| drawn(s, clip, t));
    let want = look(&s, clip);
    s.execute("timeline.razor", json!({"clip": clip.0, "time": Tick::from_seconds_f64(3.7).0})).unwrap();
    let q = s.active_sequence().unwrap();
    let right = q.video_tracks.iter().flat_map(|t| &t.items).find(|i| i.start == Tick::from_seconds_f64(3.7)).unwrap().id;
    assert_eq!(look(&s, right), want);
    s.execute("edit.undo", json!({})).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("word.fcgt").to_string_lossy().to_string();
    s.execute("graphics.template.export", json!({"clip": clip.0, "name": "Word", "path": path})).unwrap();
    let r = s.execute("graphics.template.apply", json!({"template": path, "time": 20 * SEC})).unwrap();
    let placed = ClipId(r["clip"].as_u64().unwrap());
    // the clip starts at 3 s on the timeline, the placed one at 20 s
    assert_eq!([20.8, 21.5].map(|t| drawn(&s, placed, t)), want);
}

#[test]
fn bad_targets_are_errors() {
    let (mut s, clip) = animated();
    let steps = s.history.undo.len();
    for (cmd, p) in [
        ("graphics.charAnimation", json!({"clip": clip.0, "start": 6, "end": 11})),
        ("graphics.charAnimation", json!({"clip": clip.0, "start": 6, "end": 11, "props": ["font"]})),
        ("graphics.charAnimation", json!({"clip": clip.0, "start": 6, "end": 6, "props": ["size"]})),
        ("graphics.charAnimation", json!({"clip": 999, "props": ["size"]})),
        ("graphics.deleteCharKeyframes", json!({"clip": clip.0, "start": 6, "end": 11, "keyframes": [{"prop": "size", "time": 1}]})),
        ("graphics.deleteCharKeyframes", json!({"clip": clip.0, "start": 6, "end": 11, "keyframes": [{"prop": "size"}]})),
        ("graphics.moveCharKeyframes", json!({"clip": clip.0, "start": 6, "end": 11, "keyframes": [{"prop": "size", "time": -SEC}], "delta": 1})),
        ("graphics.setCharInterpolation", json!({"clip": clip.0, "start": 0, "end": 5, "keyframes": keys(&s, clip, "size"), "interpolation": "hold"})),
    ] {
        assert!(s.execute(cmd, p.clone()).is_err(), "{cmd} {p}");
    }
    assert_eq!(s.history.undo.len(), steps);
}
