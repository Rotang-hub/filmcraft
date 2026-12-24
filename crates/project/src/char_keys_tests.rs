use filmcraft_geom::Vec2;

use super::*;
use crate::graphic::{LayerContent, eval_layer, new_text_layer};
use crate::graphic_design::{adjust_runs, apply_char_style, char_style_at};

const RED: ParamValue = ParamValue::Color([1.0, 0.0, 0.0, 1.0]);

/// "Night Drive" with "Drive" (6..11) going from the layer's size to 120 and to red over 1000 ticks.
fn driving() -> EffectInstance {
    let mut e = new_text_layer("Night Drive", Vec2::new(100.0, 100.0), 60.0);
    let ids = ["size", "fill_color"];
    let runs = animate(&e, (6, 11), &ids, true, Tick(0), Interpolation::Bezier);
    set_runs(&mut e, runs);
    let end = CharStyle { size: Some(120.0), fill: RED.as_color(), ..Default::default() };
    let runs = apply_char_style_at(runs_of(&e), 11, 6, 11, &end, Tick(1000));
    set_runs(&mut e, runs);
    e
}

fn drawn(e: &EffectInstance, t: i64) -> Vec<(std::ops::Range<usize>, CharStyle)> {
    match eval_layer(e, Tick(t), (1920, 1080)).map(|s| s.content) {
        Some(LayerContent::Text(t)) => t.runs,
        other => panic!("a text layer: {other:?}"),
    }
}

/// Only the word changes, from what the layer shows to the new values, easing at both ends, and
/// what is drawn is a plain style at every time.
#[test]
fn a_word_grows_and_turns_red_smoothly() {
    let e = driving();
    let white = e.params["fill_color"].value.as_color().unwrap_or_default();
    let size = |t: i64| drawn(&e, t).first().and_then(|(_, s)| s.size).unwrap_or(0.0);
    let green = |t: i64| drawn(&e, t).first().and_then(|(_, s)| s.fill).map_or(-1.0, |c| c[1]);
    assert_eq!((size(-50), size(0), size(1000), size(5000)), (60.0, 60.0, 120.0, 120.0));
    assert_eq!((green(0), green(1000)), (white[1], 0.0));
    let sizes: Vec<f32> = (0..=10).map(|i| size(i * 100)).collect();
    assert!(sizes.windows(2).all(|w| w[0] < w[1]), "{sizes:?}");
    // slower at both ends than in the middle
    assert!(sizes[1] - sizes[0] < sizes[5] - sizes[4] && sizes[10] - sizes[9] < sizes[5] - sizes[4], "{sizes:?}");
    for t in [0, 500, 1000] {
        let runs = drawn(&e, t);
        assert_eq!(runs.iter().map(|(r, _)| r.clone()).collect::<Vec<_>>(), vec![6..11], "only the word");
        assert!(runs.iter().all(|(_, s)| s.keys.is_empty()));
    }
}

/// Keyframes follow their characters through typing, a style on part of them, and saving.
#[test]
fn keyframes_stay_on_their_characters() {
    let e = driving();
    let runs = adjust_runs("Night Drive", "Nights, Drive", runs_of(&e));
    assert_eq!(runs.iter().map(|r| (r.start, r.end)).collect::<Vec<_>>(), vec![(8, 13)]);
    assert_eq!(runs[0].style, runs_of(&e)[0].style);
    // bold on "ri": three runs, all still animated
    let bold = CharStyle { faux_bold: Some(true), ..Default::default() };
    let runs = apply_char_style(runs_of(&e), 11, 7, 9, &bold);
    assert_eq!(runs.len(), 3);
    assert!(runs.iter().all(|r| r.style.keys.len() == 2));
    let json = serde_json::to_string(&e).unwrap();
    let back: EffectInstance = serde_json::from_str(&json).unwrap();
    assert_eq!(back, e);
    // a style without keyframes is written as before
    assert!(!serde_json::to_string(&bold).unwrap().contains("keys"));
}

/// Off keeps what shows at that moment; on and off again leaves nothing behind.
#[test]
fn switching_off_keeps_the_value_shown() {
    let e = driving();
    let runs = animate(&e, (0, 11), &["size", "fill_color"], false, Tick(1000), Interpolation::Linear);
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].style, CharStyle { size: Some(120.0), fill: RED.as_color(), ..Default::default() });
    // at the start the word looks as the layer does: no override left
    assert!(animate(&e, (0, 11), &["size", "fill_color"], false, Tick(0), Interpolation::Linear).is_empty());
    // half of the word: the other half goes on
    let runs = animate(&e, (6, 8), &["size"], false, Tick(1000), Interpolation::Linear);
    assert_eq!((char_style_at(&runs, 7).size, char_style_at(&runs, 7).keys.len()), (Some(120.0), 1));
    assert_eq!((char_style_at(&runs, 8).size, char_style_at(&runs, 8).keys.len()), (None, 2));
}

/// A property whose last keyframe is taken away is a plain override again.
#[test]
fn the_last_keyframe_leaves_a_plain_value() {
    let mut e = driving();
    for (gone, left) in [(0, 1), (1000, 0)] {
        let runs = edit_keys(&e, (6, 11), &["size"], Tick(0), |_, p| {
            p.remove_keyframe_at(Tick(gone));
        });
        set_runs(&mut e, runs);
        assert_eq!(params_in(runs_of(&e), (0, 11), "size").iter().map(|p| p.keyframes.len()).sum::<usize>(), left);
    }
    let s = char_style_at(runs_of(&e), 6);
    assert_eq!(s.size, Some(120.0));
    assert!(!s.keys.contains_key("size") && s.keys.contains_key("fill_color"));
}

/// Setting a value on the animated word before its first keyframe eases as the rest does; a plain
/// value elsewhere stays plain.
#[test]
fn a_value_goes_to_a_keyframe_only_where_there_are_keyframes() {
    let e = driving();
    let small = CharStyle { size: Some(40.0), ..Default::default() };
    let runs = apply_char_style_at(runs_of(&e), 11, 0, 11, &small, Tick(-500));
    assert_eq!(char_style_at(&runs, 0), small, "\"Night\" has no keyframes");
    let word = char_style_at(&runs, 6);
    let keys = &word.keys["size"].keyframes;
    assert_eq!(keys.iter().map(|k| (k.time, k.interp)).collect::<Vec<_>>(), [-500, 0, 1000].map(|t| (Tick(t), Interpolation::Bezier)));
    assert_eq!((word.size, word.at(Tick(-500)).size), (None, Some(40.0)));
}
