//! The Effects panel's own bins: right-click the list's empty space, name the new bin, drag effects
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
    assert!(d.element("effects.binName").is_some(), "the name dialog is open");
    d.ok("ui.type", json!({"text": "Often Used"}));
    d.frames(2);
    d.click("effects.binName.ok");
    d.frames(3);
    assert!(d.element("effects.binName").is_none(), "the dialog closes");
    assert_eq!(d.app().session.prefs.effect_bins.first().map(|b| b.name.clone()), Some("Often Used".to_string()));
    assert!(d.element("effects.bin.Often Used").is_some(), "the bin is in the tree");
    // search for an effect and drag it from its folder onto the bin
    d.app().ui.effects_search = "Balance".into();
    d.frames(3);
    let item = d.ids("effects.item.").into_iter().next().expect("an effect row");
    let id = item.trim_start_matches("effects.item.").to_string();
    d.ok("ui.drag", json!({"from": {"id": item}, "to": {"id": "effects.bin.Often Used"}, "steps": 8}));
    d.frames(3);
    let bin = d.app().session.prefs.effect_bins[0].clone();
    assert_eq!(bin.effects, std::slice::from_ref(&id), "the effect was added to the bin");
    assert!(d.element(&format!("effects.binItem.Often Used.{id}")).is_some(), "it shows in the bin");
    assert!(d.element(&format!("effects.item.{id}")).is_some(), "and stays in its own folder");
    d.app().ui.effects_search.clear();
    d.frames(3);
    // right-click the entry ▸ Remove from Bin
    // the pointer's own right-click on the entry
    let r = d.element(&format!("effects.binItem.Often Used.{id}")).expect("the entry");
    d.ok("ui.click", json!({"x": r[0] + r[2] / 2.0, "y": r[1] + r[3] / 2.0, "button": "right"}));
    d.frames(3);
    d.click("effects.binItemMenu.remove");
    d.frames(2);
    assert!(d.app().session.prefs.effect_bins[0].effects.is_empty());
    // a taken name is refused and the dialog stays open
    right_click_empty(&mut d);
    d.frames(3);
    d.ok("ui.type", json!({"text": "Often Used"}));
    d.frames(2);
    d.click("effects.binName.ok");
    d.frames(3);
    assert!(d.element("effects.binName").is_some(), "still open after a refused name");
    assert_eq!(d.app().session.prefs.effect_bins.len(), 1);
    d.click("effects.binName.cancel");
    d.frames(2);
    assert!(d.element("effects.binName").is_none());
}

/// Right-click the list's empty space, below its last row.
fn right_click_empty(d: &mut Driver) {
    let list = d.element("effects.list").expect("the tree");
    let bottom = d
        .ids("effects.")
        .into_iter()
        .filter(|id| id.starts_with("effects.folder.") || id.starts_with("effects.bin."))
        .filter_map(|id| d.element(&id))
        .map(|r| r[1] + r[3])
        .fold(list[1], f32::max);
    assert!(list[1] + list[3] > bottom + 20.0, "the list has empty space below its rows: {list:?}, rows end at {bottom}");
    let y = (bottom + list[1] + list[3]) / 2.0;
    d.ok("ui.click", json!({"x": list[0] + list[2] / 2.0, "y": y, "button": "right"}));
}

/// Press on `from`, move to `to` and release, with real pointer events.
fn mouse_drag(d: &mut Driver, from: &str, to: &str) {
    let a = d.element(from).unwrap_or_else(|| panic!("no {from}"));
    let b = d.element(to).unwrap_or_else(|| panic!("no {to}"));
    crate::support::pointer_drag(d, egui::pos2(a[0] + 60.0, a[1] + a[3] / 2.0), egui::pos2(b[0] + 60.0, b[1] + b[3] / 2.0), 12);
    d.frames(3);
}

#[test]
fn the_mouse_drags_effects_and_effect_presets_into_a_bin() {
    let mut d = Driver::open(demo_session(), builder());
    d.ok("ui.panel.show", json!({"panel": "Effects"}));
    d.app().ui.expanded_fx.clear();
    d.exec("effects.newBin", json!({"name": "Favs"}));
    d.frames(3);
    // an effect in an open folder further down
    d.click("effects.folder.Video Transitions");
    d.frames(2);
    d.click("effects.folder.Video Transitions/Dissolve");
    d.frames(2);
    let item = d.ids("effects.item.").into_iter().next().expect("an effect row");
    mouse_drag(&mut d, &item, "effects.bin.Favs");
    // an effect preset from the Presets folder
    d.app().ui.expanded_fx.clear();
    d.frames(2);
    d.click("effects.folder.Presets");
    d.frames(2);
    let preset = d.ids("effects.preset.").into_iter().next().expect("a preset row");
    mouse_drag(&mut d, &preset, "effects.bin.Favs");
    let bin = d.app().session.prefs.effect_bins[0].clone();
    assert_eq!(bin.effects.len(), 2, "{bin:?}");
    assert_eq!(bin.effects[0], item.trim_start_matches("effects.item."));
    assert_eq!(bin.effects[1], format!("preset:{}", preset.trim_start_matches("effects.preset.")));
    // both show in the open bin
    d.frames(2);
    for e in &bin.effects {
        assert!(d.element(&format!("effects.binItem.Favs.{e}")).is_some(), "{e} shows in the bin");
    }
}
