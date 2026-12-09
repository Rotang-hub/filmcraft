//! Fork feature: the Music Suggestions panel measures the user's music folder, suggests songs for
//! a range and places the chosen one on a music track over it.

use serde_json::json;

use crate::support::{Drive, Launch, builder, demo_session, driver};

driver!(Driver);

const SR: u32 = 22_050;

fn beat(bpm: f64, secs: f64) -> Vec<f32> {
    let period = 60.0 / bpm;
    (0..(secs * SR as f64) as usize)
        .map(|i| {
            let t = i as f64 / SR as f64;
            let since = t % period;
            let click = if since < 0.06 { (-since * 60.0).exp() * (2.0 * std::f64::consts::PI * 900.0 * t).sin() * 0.6 } else { 0.0 };
            (click + 0.05 * (2.0 * std::f64::consts::PI * 110.0 * t).sin()) as f32
        })
        .collect()
}

/// Run frames until `done` holds (the panel's worker thread finishes), at most ~10 s.
fn until(d: &mut Driver, mut done: impl FnMut(&mut Driver) -> bool) -> bool {
    for _ in 0..1000 {
        d.frames(1);
        if done(d) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    false
}

#[test]
fn the_panel_measures_a_folder_and_places_a_suggested_song() {
    let dir = tempfile::tempdir().unwrap();
    let music = dir.path().join("BGM").join("Funk");
    std::fs::create_dir_all(&music).unwrap();
    for (name, bpm) in [("Quick Step", 140.0), ("Slow Walk", 80.0)] {
        std::fs::write(music.join(format!("{name}.wav")), filmcraft_media::wav::write_wav16(&beat(bpm, 40.0), 1, SR)).unwrap();
    }
    let mut s = demo_session();
    s.prefs_path = Some(dir.path().join("preferences.json"));
    s.execute("bgm.folders", json!({"add": dir.path().join("BGM").to_string_lossy()})).unwrap();
    let mut d = Driver::open(s, builder());
    d.frames(4);
    d.ok("ui.menu.invoke", json!({"id": "window.panel.Bgm"}));
    d.frames(3);
    d.click("bgm.scan");
    assert!(until(&mut d, |d| d.app().session.bgm.songs.len() == 2), "both songs measured; status: {}", d.app().ui.status);
    assert!(dir.path().join("bgm.json").exists(), "the library is kept beside the preferences");
    // suggest for 1–9 s (In and Out)
    d.exec("markers.markIn", json!({"time": filmcraft_time::Tick::from_seconds_f64(1.0).0}));
    d.exec("markers.markOut", json!({"time": filmcraft_time::Tick::from_seconds_f64(9.0).0}));
    d.click("bgm.suggest");
    assert!(until(&mut d, |d| d.ids("bgm.pick.").iter().any(|i| i == "bgm.pick.1.place")), "two suggestions listed; status: {}", d.app().ui.status);
    let tracks = d.app().session.active_sequence().unwrap().audio_tracks.len();
    d.click("bgm.pick.0.place");
    let q = d.app().session.active_sequence().unwrap();
    assert_eq!(q.audio_tracks.len(), tracks + 1, "placed on a new music track; status: {}", d.app().ui.status);
    let clip = q.audio_tracks.last().unwrap().items.first().expect("the song").clone();
    assert!((clip.start.seconds() - 1.0).abs() < 0.1 && clip.end().seconds() <= 9.1, "over In to Out: {clip:?}");
    // learning from it remembers the scene and the song's folder
    d.click("bgm.learn");
    assert!(until(&mut d, |d| !d.app().session.bgm.samples.is_empty()), "learned; status: {}", d.app().ui.status);
    assert_eq!(d.app().session.bgm.samples[0].genre, "Funk");
}
