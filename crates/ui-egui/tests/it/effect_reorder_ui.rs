//! Fork feature: an added effect's context menu in Effect Controls moves it up or down among the
//! added effects (Motion, Opacity and the other fixed effects keep their place).

use crate::support::{Drive, Launch, builder, demo_session, driver};
use serde_json::{Value, json};

driver!(Driver);

fn added(d: &mut Driver, clip: u64) -> Vec<String> {
    let seq = d.exec("sequence.inspect", json!({}));
    let clips: Vec<Value> = seq["video"][0]["items"].as_array().cloned().unwrap_or_default();
    let c = clips.iter().find(|c| c["clip"].as_u64() == Some(clip)).expect("the clip").clone();
    c["effects"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["effect"].as_str().map(str::to_string))
        .filter(|e| ["gaussian_blur", "tint", "mirror"].contains(&e.as_str()))
        .collect()
}

fn reveal(d: &mut Driver, id: &str) {
    crate::support::reveal_in_effect_controls(d, id, |d, id| d.element_rect(id).unwrap_or_else(|| panic!("no {id}")));
}

#[test]
fn the_effect_menu_moves_an_added_effect_down_and_up() {
    let mut d = Driver::open(demo_session(), builder());
    let seq = d.exec("sequence.inspect", json!({}));
    let clip = seq["video"][0]["items"][0]["clip"].as_u64().expect("a clip on V1");
    d.exec("timeline.select", json!({"clips": [clip]}));
    for fx in ["Gaussian Blur", "Tint", "Mirror"] {
        d.exec("effects.apply", json!({"effect": fx}));
    }
    d.ok("ui.panel.show", json!({"panel": "Effect Controls"}));
    d.frames(3);
    let before = added(&mut d, clip);
    assert_eq!(before.first().map(String::as_str), Some("gaussian_blur"));
    reveal(&mut d, "effectControls.effect.gaussian_blur");
    d.ok("ui.click", json!({"id": "effectControls.effect.gaussian_blur", "button": "right"}));
    d.frames(3);
    d.click("effectControls.effect.gaussian_blur.moveDown");
    d.frames(3);
    let after = added(&mut d, clip);
    let at = |v: &[String]| v.iter().position(|e| e == "gaussian_blur").expect("blur");
    assert!(at(&after) > at(&before), "Move Effect Down moved it later: {after:?}");
    reveal(&mut d, "effectControls.effect.gaussian_blur");
    d.ok("ui.click", json!({"id": "effectControls.effect.gaussian_blur", "button": "right"}));
    d.frames(3);
    d.click("effectControls.effect.gaussian_blur.moveUp");
    d.frames(3);
    assert_eq!(added(&mut d, clip), before, "Move Effect Up put it back");
}
