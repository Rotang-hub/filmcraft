use serde_json::json;

use crate::Session;

fn session() -> (Session, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let s = Session { prefs_path: Some(dir.path().join("preferences.json")), ..Default::default() };
    (s, dir)
}

#[test]
fn bins_are_made_filled_renamed_and_kept_in_the_preferences_file() {
    let (mut s, dir) = session();
    s.execute("effects.newBin", json!({"name": "  자주 쓰는 효과 "})).unwrap();
    let blur = filmcraft_project::effect_defs().first().unwrap().id;
    assert_eq!(s.execute("effects.addToBin", json!({"bin": "자주 쓰는 효과", "effect": blur})).unwrap()["added"], true);
    // a second drop of the same effect changes nothing
    assert_eq!(s.execute("effects.addToBin", json!({"bin": 1, "effect": blur})).unwrap()["added"], false);
    let preset = filmcraft_render::lumetri_presets::presets().first().unwrap().name;
    s.execute("effects.addToBin", json!({"bin": 1, "effect": format!("lumetri:{preset}")})).unwrap();
    // an effect preset (the Presets folder) too
    let saved = s.presets.all().first().map(|p| p.name.clone()).expect("a built-in preset");
    s.execute("effects.addToBin", json!({"bin": 1, "effect": format!("preset:{saved}")})).unwrap();
    s.execute("effects.renameBin", json!({"bin": "자주 쓰는 효과", "name": "즐겨찾기"})).unwrap();
    let bins = s.execute("effects.bins", json!({})).unwrap();
    assert_eq!(bins["bins"][0]["name"], "즐겨찾기");
    assert_eq!(bins["bins"][0]["effects"].as_array().unwrap().len(), 3);
    // a new session reads them back
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.path().join("preferences.json")).unwrap()).unwrap();
    assert_eq!(saved["effectBins"][0]["name"], "즐겨찾기");
    s.execute("effects.removeFromBin", json!({"bin": "즐겨찾기", "effect": blur})).unwrap();
    assert_eq!(s.prefs.effect_bins[0].effects.len(), 2);
    s.execute("effects.deleteBin", json!({"bin": "즐겨찾기"})).unwrap();
    assert!(s.prefs.effect_bins.is_empty());
}

#[test]
fn bad_names_unknown_effects_and_duplicates_are_errors() {
    let (mut s, _dir) = session();
    for bad in [json!({}), json!({"name": ""}), json!({"name": "   "}), json!({"name": "a\u{7}b"}), json!({"name": "x".repeat(65)})] {
        assert!(s.execute("effects.newBin", bad.clone()).is_err(), "{bad}");
    }
    s.execute("effects.newBin", json!({"name": "Favs"})).unwrap();
    assert!(s.execute("effects.newBin", json!({"name": "favs"})).is_err(), "names are unique, case aside");
    s.execute("effects.newBin", json!({"name": "Other"})).unwrap();
    assert!(s.execute("effects.renameBin", json!({"bin": "Other", "name": "FAVS"})).is_err());
    assert!(s.execute("effects.addToBin", json!({"bin": "Favs", "effect": "no_such_effect"})).is_err());
    assert!(s.execute("effects.addToBin", json!({"bin": "Favs", "effect": "lumetri:no such preset"})).is_err());
    assert!(s.execute("effects.addToBin", json!({"bin": "Favs", "effect": "preset:no such preset"})).is_err());
    assert!(s.execute("effects.addToBin", json!({"bin": "Nope", "effect": "gaussian_blur"})).is_err());
    for bin in [json!(0), json!(99), json!(-1), json!(null), json!([1])] {
        assert!(s.execute("effects.deleteBin", json!({"bin": bin})).is_err(), "{bin}");
    }
    assert_eq!(s.prefs.effect_bins.len(), 2);
}
