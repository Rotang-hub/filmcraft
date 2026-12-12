//! Fork feature: the Sequence Library panel saves a sequence under a typed name and places it
//! back on the timeline as a nested clip.

use serde_json::json;

use crate::support::{Drive, Launch, builder, demo_session, driver};

driver!(Driver);

#[test]
fn the_panel_saves_a_sequence_and_places_it_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = demo_session();
    s.prefs_path = Some(dir.path().join("preferences.json"));
    let main = s.state.active_sequence.unwrap();
    s.state.project_selection = vec![main];
    let mut d = Driver::open(s, builder());
    d.frames(3);
    d.ok("ui.menu.invoke", json!({"id": "window.panel.SequenceLibrary"}));
    d.frames(3);
    d.click("seqlib.save");
    d.frames(2);
    d.click("seqlib.saveName");
    d.ok("ui.key", json!({"key": "Cmd+A"}));
    d.ok("ui.type", json!({"text": "My Intro"}));
    d.frames(2);
    d.click("seqlib.saveConfirm");
    d.frames(3);
    assert!(dir.path().join("Sequence Library").join("My Intro.fcproj").is_file(), "saved under the typed name; status: {}", d.app().ui.status);
    // placed back at the playhead, as a nested clip of a new "My Intro" sequence
    d.exec("playhead.set", json!({"time": 0}));
    d.frames(2);
    d.click("seqlib.entry.0.place");
    let s = &d.app().session;
    let placed = s
        .active_sequence()
        .unwrap()
        .all_tracks()
        .flat_map(|t| t.items.iter())
        .any(|c| c.start.0 == 0 && s.project.item(c.item).is_some_and(|i| i.name == "My Intro" && i.as_sequence().is_some()));
    assert!(placed, "a My Intro clip at the playhead; status: {}", d.app().ui.status);
}
