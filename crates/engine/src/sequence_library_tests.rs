use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use filmcraft_project::{ItemId, ItemKind};

use crate::Session;

fn temp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("filmcraft-seqlib-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn session(dir: &Path) -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s.prefs_path = Some(dir.join("preferences.json"));
    s
}

/// A nested sequence ("Intro") holding a nested sequence ("Inner"), with a keyframed Scale on
/// one of its clips; returns the Intro item.
fn intro(s: &mut Session) -> ItemId {
    let q = s.active_sequence().unwrap();
    let clips: Vec<u64> = q.video_tracks[0].items.iter().take(2).map(|i| i.id.0).collect();
    s.execute("timeline.select", json!({"clips": [clips[0]]})).unwrap();
    s.execute("clip.nest", json!({"name": "Inner"})).unwrap();
    let q = s.active_sequence().unwrap();
    let inner_clip = q.video_tracks[0].items.iter().find(|i| s.project.item(i.item).is_some_and(|x| x.name == "Inner")).unwrap().id.0;
    s.execute("timeline.select", json!({"clips": [inner_clip, clips[1]]})).unwrap();
    s.execute("clip.nest", json!({"name": "Intro"})).unwrap();
    let intro = s.project.items.iter().find(|(_, i)| i.name == "Intro").map(|(id, _)| *id).unwrap();
    // a keyframed effect inside Intro
    let iq = s.project.sequence(intro).unwrap();
    let c = iq.video_tracks.iter().flat_map(|t| t.items.iter()).find(|i| s.project.item(i.item).is_some_and(|x| x.as_sequence().is_none())).unwrap().id;
    s.state.active_sequence = Some(intro);
    s.execute("effects.setParam", json!({"clip": c.0, "effect": "motion", "param": "scale", "value": 130.0, "keyframe": true, "time": 0})).unwrap();
    // and a sound file on its own track
    let wav = s.prefs_path.as_ref().unwrap().parent().unwrap().join("whoosh.wav");
    let tone: Vec<f32> = (0..22_050).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
    std::fs::write(&wav, filmcraft_media::wav::write_wav16(&tone, 1, 22_050)).unwrap();
    let r = s.execute("file.import", json!({"paths": [wav.to_string_lossy()]})).unwrap();
    let item = r["items"][0].as_u64().unwrap();
    s.execute("timeline.place", json!({"item": item, "time": 0, "audioTrack": "new", "video": false, "audio": true})).unwrap();
    intro
}

fn names(s: &Session, ids: &[Value]) -> BTreeSet<String> {
    ids.iter().filter_map(|v| v.as_u64()).filter_map(|i| s.project.item(ItemId(i))).map(|i| i.name.clone()).collect()
}

#[test]
fn a_saved_sequence_comes_back_whole_in_another_project() {
    let dir = temp("whole");
    let mut s = session(&dir);
    let id = intro(&mut s);
    s.state.project_selection = vec![id];
    let r = s.execute("seqlib.save", json!({})).unwrap();
    assert_eq!(r["name"], "Intro");
    assert!(dir.join(super::DIR).join("Intro.fcproj").is_file());
    let list = s.execute("seqlib.list", json!({})).unwrap();
    assert_eq!(list["entries"][0]["name"], "Intro", "{list}");
    assert_eq!(list["entries"][0]["sequences"], 2, "Intro and the Inner nested in it: {list}");

    // another project: everything comes in under a bin named after the entry
    s.execute("file.newProject", json!({"name": "Next", "force": true})).unwrap();
    let before = s.project.items.len();
    let r = s.execute("seqlib.insert", json!({"name": "Intro"})).unwrap();
    let root = ItemId(r["item"].as_u64().unwrap());
    let added = r["items"].as_array().unwrap().clone();
    assert_eq!(s.project.items.len(), before + added.len());
    assert!(names(&s, &added).is_superset(&["Intro".to_string(), "Inner".to_string()].into()), "{:?}", names(&s, &added));
    // the references inside point at this project's items
    let q = s.project.sequence(root).expect("Intro is a sequence");
    let used: Vec<ItemId> = q.all_tracks().flat_map(|t| t.items.iter().map(|c| c.item)).collect();
    assert!(used.iter().all(|i| s.project.item(*i).is_some()), "every clip's item is in the project");
    let inner = used.iter().copied().find(|i| s.project.item(*i).is_some_and(|x| x.name == "Inner")).expect("Inner nested in Intro");
    let inner_items: Vec<ItemId> = s.project.sequence(inner).unwrap().all_tracks().flat_map(|t| t.items.iter().map(|c| c.item)).collect();
    assert!(!inner_items.is_empty() && inner_items.iter().all(|i| s.project.item(*i).is_some()));
    // the keyframes came along
    let animated =
        q.all_tracks().flat_map(|t| t.items.iter()).any(|c| c.effect("motion").and_then(|e| e.param("scale")).is_some_and(|p| !p.keyframes.is_empty()));
    assert!(animated, "the keyframed Scale is kept");
    // one undo step takes it all back
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project.items.len(), before);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn inserting_twice_makes_separate_copies_sharing_the_media() {
    let dir = temp("twice");
    let mut s = session(&dir);
    let id = intro(&mut s);
    s.execute("seqlib.save", json!({"item": id.0, "name": "Opener"})).unwrap();
    // into the same project: its media is there already, so only the sequences are new
    let a = s.execute("seqlib.insert", json!({"name": "Opener"})).unwrap();
    let b = s.execute("seqlib.insert", json!({"name": "Opener"})).unwrap();
    assert!(a["reusedMedia"].as_u64().unwrap() > 0, "{a}");
    assert_ne!(a["item"], b["item"]);
    let (ia, ib): (BTreeSet<u64>, BTreeSet<u64>) =
        (a["items"].as_array().unwrap().iter().filter_map(Value::as_u64).collect(), b["items"].as_array().unwrap().iter().filter_map(Value::as_u64).collect());
    assert!(ia.is_disjoint(&ib), "two copies, no shared items");
    let file_media = |i: &u64| {
        s.project.item(ItemId(*i)).is_some_and(|x| matches!(&x.kind, ItemKind::Media(m) if matches!(m.media, filmcraft_project::MediaRef::File { .. })))
    };
    assert!(!ia.iter().any(file_media), "the sound file is not imported twice");
    // the copies' nested clips point at their own Inner
    let inner_of = |s: &Session, root: u64| {
        s.project
            .sequence(ItemId(root))
            .unwrap()
            .all_tracks()
            .flat_map(|t| t.items.iter().map(|c| c.item))
            .find(|i| s.project.item(*i).is_some_and(|x| x.name == "Inner"))
    };
    assert_ne!(inner_of(&s, a["item"].as_u64().unwrap()), inner_of(&s, b["item"].as_u64().unwrap()));
    // and a name already in the library is not overwritten unless asked
    assert!(s.execute("seqlib.save", json!({"item": id.0, "name": "Opener"})).is_err());
    assert!(s.execute("seqlib.save", json!({"item": id.0, "name": "Opener", "overwrite": true})).is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn place_puts_the_sequence_on_the_timeline_as_a_nested_clip() {
    let dir = temp("place");
    let mut s = session(&dir);
    let id = intro(&mut s);
    s.execute("seqlib.save", json!({"item": id.0, "name": "Outro"})).unwrap();
    let main = s.project.items.iter().find(|(_, i)| i.as_sequence().is_some() && i.name != "Intro" && i.name != "Inner").map(|(id, _)| *id).unwrap();
    s.state.active_sequence = Some(main);
    let r = s.execute("seqlib.insert", json!({"name": "Outro", "place": true, "time": 0})).unwrap();
    let root = ItemId(r["item"].as_u64().unwrap());
    let q = s.active_sequence().unwrap();
    assert!(q.all_tracks().flat_map(|t| t.items.iter()).any(|c| c.item == root && c.start.0 == 0), "a clip of the inserted sequence at 0");
    // rename and delete
    s.execute("seqlib.rename", json!({"name": "Outro", "to": "Ending"})).unwrap();
    let list = s.execute("seqlib.list", json!({})).unwrap();
    assert_eq!(list["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect::<Vec<_>>(), vec!["Ending"]);
    let r = s.execute("seqlib.insert", json!({"name": "Ending"})).unwrap();
    assert_eq!(s.project.item(ItemId(r["item"].as_u64().unwrap())).unwrap().name, "Ending", "the sequence carries the new name");
    s.execute("seqlib.delete", json!({"name": "Ending"})).unwrap();
    assert!(s.execute("seqlib.list", json!({})).unwrap()["entries"].as_array().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// An adjustment layer clip with a keyframed blur over the first clip, on V2; returns its clip.
fn adjustment(s: &mut Session) -> u64 {
    let item = s.execute("file.newAdjustmentLayer", json!({"seconds": 3.0})).unwrap()["item"].as_u64().unwrap();
    let r = s.execute("timeline.place", json!({"item": item, "track": "V2", "time": 0})).unwrap();
    let clip = r["clips"][0].as_u64().unwrap();
    s.execute("effects.apply", json!({"clips": [clip], "effect": "gaussian_blur"})).unwrap();
    s.execute("effects.setParam", json!({"clip": clip, "effect": "gaussian_blur", "param": "blurriness", "value": 20.0, "keyframe": true, "time": 0})).unwrap();
    s.execute("timeline.select", json!({"clips": [clip]})).unwrap();
    clip
}

fn blur_keys(c: &filmcraft_project::TrackItem) -> usize {
    c.effect("gaussian_blur").and_then(|e| e.param("blurriness")).map_or(0, |p| p.keyframes.len())
}

#[test]
fn an_adjustment_layer_is_kept_with_its_effects_and_placed_above_the_footage() {
    let dir = temp("adjust");
    let mut s = session(&dir);
    let clip = adjustment(&mut s);
    let q = s.active_sequence().unwrap();
    let original = q.find_item(filmcraft_project::ClipId(clip)).unwrap().1.clone();
    let r = s.execute("seqlib.save", json!({"name": "Soft Blur"})).unwrap();
    assert_eq!(r["kind"], "adjustmentLayer", "the selected adjustment clip is what is saved: {r}");
    let list = s.execute("seqlib.list", json!({})).unwrap();
    assert_eq!(list["entries"][0]["kind"], "adjustmentLayer");

    // later in the same sequence: it goes above whatever is under it there
    let at = original.end() + filmcraft_time::Tick::from_seconds_f64(1.0);
    let before = s.project.items.len();
    let r = s.execute("seqlib.insert", json!({"name": "Soft Blur", "time": at.0})).unwrap();
    let q = s.active_sequence().unwrap();
    let new = q.find_item(filmcraft_project::ClipId(r["clip"].as_u64().unwrap())).unwrap();
    let (track_idx, c) = (q.video_tracks.iter().position(|t| t.items.iter().any(|i| i.id == new.1.id)).unwrap(), new.1.clone());
    assert_eq!((c.start, c.duration), (at, original.duration));
    assert!(blur_keys(&c) > 0, "the keyframed blur came along");
    assert!(matches!(s.project.item(c.item).unwrap().kind, ItemKind::AdjustmentLayer { .. }) && c.item != original.item, "a new adjustment layer item");
    assert_eq!(s.project.items.len(), before + 1);
    let over = q.video_tracks[track_idx + 1..].iter().flat_map(|t| t.items.iter()).filter(|i| i.start < c.end() && i.end() > c.start).count();
    assert_eq!(over, 0, "nothing above it");
    // one undo takes both the item and the clip away
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(s.project.items.len(), before);

    // another project's new sequence: the layer takes that sequence's frame size
    s.execute("file.newProject", json!({"name": "Other", "force": true})).unwrap();
    s.execute("file.newSequence", json!({"name": "Vertical", "width": 1080, "height": 1920})).unwrap();
    let r = s.execute("seqlib.insert", json!({"name": "Soft Blur", "time": 0})).unwrap();
    let q = s.active_sequence().unwrap();
    let c = q.find_item(filmcraft_project::ClipId(r["clip"].as_u64().unwrap())).unwrap().1.clone();
    assert!(blur_keys(&c) > 0);
    assert!(matches!(s.project.item(c.item).unwrap().kind, ItemKind::AdjustmentLayer { width: 1080, height: 1920, .. }));
    let _ = std::fs::remove_dir_all(&dir);
}
