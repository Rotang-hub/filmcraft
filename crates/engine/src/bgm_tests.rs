use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::*;
use crate::Session;

const SR: u32 = 22_050;

/// `secs` of a beat at `bpm`: a short decaying tone at every beat over a quiet pad.
fn beat(bpm: f64, secs: f64, tone: f64) -> Vec<f32> {
    let n = (secs * SR as f64) as usize;
    let period = 60.0 / bpm;
    (0..n)
        .map(|i| {
            let t = i as f64 / SR as f64;
            let since = t % period;
            let click = if since < 0.06 { (-since * 60.0).exp() * (2.0 * std::f64::consts::PI * tone * t).sin() * 0.6 } else { 0.0 };
            let pad = 0.05 * (2.0 * std::f64::consts::PI * 110.0 * t).sin();
            (click + pad) as f32
        })
        .collect()
}

fn write(dir: &Path, folder: &str, name: &str, samples: &[f32]) -> PathBuf {
    let d = dir.join(folder);
    std::fs::create_dir_all(&d).unwrap();
    let p = d.join(format!("{name}.wav"));
    std::fs::write(&p, filmcraft_media::wav::write_wav16(samples, 1, SR)).unwrap();
    p
}

fn temp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("filmcraft-bgm-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn resample(x: &[f32]) -> Vec<f32> {
    // SR is twice RATE: keep every other sample
    x.iter().step_by((SR / RATE) as usize).copied().collect()
}

#[test]
fn the_tempo_of_a_steady_beat_is_found() {
    for bpm in [92.0, 104.0, 128.0, 140.0, 150.0] {
        let got = sound_of(&resample(&beat(bpm, 40.0, 900.0))).bpm as f64;
        let off = (got / bpm).log2().abs();
        assert!(off < 0.03, "{bpm} BPM measured as {got}");
    }
    let still: Vec<f32> = (0..SR as usize * 20).map(|i| 0.1 * (i as f32 * 0.05).sin()).collect();
    assert_eq!(sound_of(&resample(&still)).bpm, 0.0, "a steady tone has no beat");
}

#[test]
fn bright_and_loud_songs_measure_brighter_and_louder() {
    let low = sound_of(&resample(&beat(120.0, 20.0, 200.0)));
    let high = sound_of(&resample(&beat(120.0, 20.0, 3_000.0)));
    assert!(high.brightness > low.brightness, "{high:?} vs {low:?}");
    let quiet: Vec<f32> = beat(120.0, 20.0, 900.0).iter().map(|x| x * 0.1).collect();
    assert!(sound_of(&resample(&beat(120.0, 20.0, 900.0))).loudness > sound_of(&resample(&quiet)).loudness + 15.0);
}

fn song(name: &str, genre: &str, bpm: f32, loudness: f32) -> Song {
    Song {
        path: format!("D:\\BGM\\{genre}\\{name}.mp3"),
        name: name.into(),
        genre: genre.into(),
        seconds: 120.0,
        sound: Sound { bpm, loudness, dynamics: 5.0, brightness: 0.2 },
        ..Song::default()
    }
}

const LIVELY: Scene = Scene { talk: 0.8, level: -12.0, peaks: 6.0, swing: 9.0, cuts: 14.0 };
const CALM: Scene = Scene { talk: 0.2, level: -30.0, peaks: 0.2, swing: 3.0, cuts: 1.0 };

fn learned_library() -> Library {
    let songs = vec![
        song("Fast One", "Funk", 150.0, -10.0),
        song("Fast Two", "Funk", 145.0, -11.0),
        song("Fast Three", "Funk", 155.0, -10.0),
        song("Slow One", "Lofi", 78.0, -20.0),
        song("Slow Two", "Lofi", 82.0, -21.0),
        song("Slow Three", "Lofi", 80.0, -19.0),
    ];
    let sample = |scene: Scene, s: &Song| Sample {
        project: "p".into(),
        sequence: "본편".into(),
        scene,
        path: s.path.clone(),
        name: s.name.clone(),
        genre: s.genre.clone(),
        sound: s.sound,
        seconds: 30.0,
        ..Sample::default()
    };
    let mut samples = Vec::new();
    for k in 0..4 {
        let jitter = k as f32 * 0.3;
        samples.push(sample(Scene { peaks: LIVELY.peaks + jitter, ..LIVELY }, &songs[k % 2]));
        samples.push(sample(Scene { cuts: CALM.cuts + jitter, ..CALM }, &songs[3 + k % 2]));
    }
    Library { songs, samples, loaded: true, ..Library::default() }
}

#[test]
fn a_scene_gets_the_music_chosen_for_scenes_like_it() {
    let lib = learned_library();
    let lively = recommend(&lib, &LIVELY, &HashSet::new(), 3);
    assert!(lively.iter().all(|p| p.genre == "Funk"), "{lively:?}");
    let calm = recommend(&lib, &CALM, &HashSet::new(), 3);
    assert!(calm.iter().all(|p| p.genre == "Lofi"), "{calm:?}");
    // a song never chosen still ranks by its folder and sound: Fast Three is suggested for lively scenes
    let all = recommend(&lib, &LIVELY, &HashSet::new(), 6);
    let rank = |n: &str| all.iter().position(|p| p.name == n).unwrap();
    assert!(rank("Fast Three") < rank("Slow One"));
    assert!(lively[0].reasons.contains(&"genre"), "{:?}", lively[0]);
}

#[test]
fn a_song_already_in_the_sequence_ranks_lower() {
    let lib = learned_library();
    let first = recommend(&lib, &LIVELY, &HashSet::new(), 1).remove(0);
    let used: HashSet<String> = [first.path.clone()].into();
    let again = recommend(&lib, &LIVELY, &used, 6);
    assert_ne!(again[0].path, first.path, "the used song is not first any more");
    assert!(again.iter().find(|p| p.path == first.path).unwrap().reasons.contains(&"used"));
}

#[test]
fn with_nothing_learned_lively_scenes_get_faster_music() {
    let mut lib = learned_library();
    lib.samples.clear();
    let lively = recommend(&lib, &LIVELY, &HashSet::new(), 1).remove(0);
    let calm = recommend(&lib, &CALM, &HashSet::new(), 1).remove(0);
    assert!(lively.bpm > calm.bpm + 30.0, "{lively:?} vs {calm:?}");
}

fn session(dir: &Path) -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s.prefs_path = Some(dir.join("preferences.json"));
    s
}

#[test]
fn folders_are_scanned_kept_and_placed_from() {
    let dir = temp("scan");
    let music = dir.join("music");
    write(&music, "Funk", "Quick Step", &beat(140.0, 50.0, 1_200.0));
    write(&music, "Lofi", "Lazy Day", &beat(80.0, 50.0, 400.0));
    let mut s = session(&dir);
    s.execute("bgm.folders", json!({"add": music.to_string_lossy()})).unwrap();
    let r = s.execute("bgm.scan", json!({})).unwrap();
    assert_eq!(r["songs"], 2, "{r}");
    let lib = s.execute("bgm.library", json!({})).unwrap();
    let quick = lib["songs"].as_array().unwrap().iter().find(|x| x["name"] == "Quick Step").unwrap().clone();
    assert_eq!(quick["genre"], "Funk");
    assert!(quick["bpm"].as_f64().unwrap() > 120.0, "{quick}");
    // kept on disk: another session reads it without measuring again
    let mut s2 = session(&dir);
    let r2 = s2.execute("bgm.scan", json!({})).unwrap();
    assert_eq!((r2["songs"].as_u64(), r2["measured"].as_u64()), (Some(2), Some(0)), "{r2}");
    // suggestions for 0–10 s, then the first one placed there, trimmed to the range
    let rec = s2.execute("bgm.recommend", json!({"start": 0.0, "end": 10.0})).unwrap();
    let picks = rec["picks"].as_array().unwrap();
    assert_eq!(picks.len(), 2, "{rec}");
    let path = picks[0]["path"].as_str().unwrap().to_string();
    let tracks_before = s2.active_sequence().unwrap().audio_tracks.len();
    s2.execute("bgm.place", json!({"path": path, "start": 2.0, "end": 10.0})).unwrap();
    let q = s2.active_sequence().unwrap();
    assert_eq!(q.audio_tracks.len(), tracks_before + 1, "no music track yet: a new one");
    let clip = q.audio_tracks.last().unwrap().items.first().expect("the song on the new track").clone();
    assert!((clip.start.seconds() - 2.0).abs() < 0.05 && (clip.duration.seconds() - 8.0).abs() < 0.05, "{clip:?}");
    // the next placement goes on the same music track
    let other = picks[1]["path"].as_str().unwrap().to_string();
    s2.execute("bgm.place", json!({"path": other, "start": 12.0, "end": 20.0})).unwrap();
    let q = s2.active_sequence().unwrap();
    assert_eq!(q.audio_tracks.len(), tracks_before + 1);
    assert_eq!(q.audio_tracks.last().unwrap().items.len(), 2);
    // learning from it: one sample per placement, with the song's folder
    let l = s2.execute("bgm.learn", json!({})).unwrap();
    assert_eq!(l["samples"], 2, "{l}");
    let genres: HashSet<String> = s2.bgm.samples.iter().map(|x| x.genre.clone()).collect();
    assert_eq!(genres, ["Funk".to_string(), "Lofi".to_string()].into());
    // learning again replaces, not adds
    s2.execute("bgm.learn", json!({})).unwrap();
    assert_eq!(s2.bgm.samples.len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}
