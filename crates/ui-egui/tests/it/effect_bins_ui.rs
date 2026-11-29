//! The Effects panel's own bins: right-click empty space ▸ New Custom Bin…, name it, drag effects
//! and Color Grading presets onto it; they stay in their own folders too.

use crate::support::{Drive, Launch, builder, demo_session, driver};
use serde_json::json;

driver!(Driver);

#[test]
fn a_new_bin_is_named_by_the_user_and_takes_dragged_effects() {
    let mut d = Driver::open(demo_session(), builder());
    d.ok("ui.panel.show", json!({"panel": "Effects"}));
    // every folder closed, so the tree leaves empty space under it
    d.app().ui.expanded_fx.clear();
    d.frames(3);
    // right-click the empty space under the tree
    right_click_empty(&mut d);
    d.frames(3);
    d.click("effects.binMenu.new");
    d.frames(3);
    assert!(d.element("effects.binName").is_some(), "the name dialog is open");
    d.ok("ui.type", json!({"text": "자주 쓰는 효과"}));
    d.frames(2);
    d.click("effects.binName.ok");
    d.frames(3);
    assert!(d.element("effects.binName").is_none(), "the dialog closes");
    assert_eq!(d.app().session.prefs.effect_bins.first().map(|b| b.name.clone()), Some("자주 쓰는 효과".to_string()));
    assert!(d.element("effects.bin.자주 쓰는 효과").is_some(), "the bin is in the tree");
    // search for an effect and drag it from its folder onto the bin
    d.app().ui.effects_search = "Balance".into();
    d.frames(3);
    let item = d.ids("effects.item.").into_iter().next().expect("an effect row");
    let id = item.trim_start_matches("effects.item.").to_string();
    d.ok("ui.drag", json!({"from": {"id": item}, "to": {"id": "effects.bin.자주 쓰는 효과"}, "steps": 8}));
    d.frames(3);
    let bin = d.app().session.prefs.effect_bins[0].clone();
    assert_eq!(bin.effects, std::slice::from_ref(&id), "the effect was added to the bin");
    assert!(d.element(&format!("effects.binItem.자주 쓰는 효과.{id}")).is_some(), "it shows in the bin");
    assert!(d.element(&format!("effects.item.{id}")).is_some(), "and stays in its own folder");
    d.app().ui.effects_search.clear();
    d.frames(3);
    // right-click the entry ▸ Remove from Bin
    d.ok("ui.click", json!({"id": format!("effects.binItem.자주 쓰는 효과.{id}"), "button": "right"}));
    d.frames(3);
    d.click("effects.binItemMenu.remove");
    d.frames(2);
    assert!(d.app().session.prefs.effect_bins[0].effects.is_empty());
    // a taken name is refused and the dialog stays open
    right_click_empty(&mut d);
    d.frames(3);
    d.click("effects.binMenu.new");
    d.frames(3);
    d.ok("ui.type", json!({"text": "자주 쓰는 효과"}));
    d.frames(2);
    d.click("effects.binName.ok");
    d.frames(3);
    assert!(d.element("effects.binName").is_some(), "still open after a refused name");
    assert_eq!(d.app().session.prefs.effect_bins.len(), 1);
    d.click("effects.binName.cancel");
    d.frames(2);
    assert!(d.element("effects.binName").is_none());
}

/// Right-click the empty space near the bottom of the tree.
fn right_click_empty(d: &mut Driver) {
    let r = d.element("effects.newBin").expect("the tree");
    d.ok("ui.click", json!({"x": r[0] + r[2] / 2.0, "y": r[1] + r[3] - 20.0, "button": "right"}));
}
