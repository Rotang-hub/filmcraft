use std::sync::Arc;

use serde_json::json;

use super::*;
use crate::speaker_captions::TEMPLATE_SUFFIX;
use craft_asr::transcribe::FixedTranscriber;
use filmcraft_project::{ParamValue, Transcript, Word};

fn sec(x: f64) -> Tick {
    Tick::from_seconds_f64(x)
}

fn target(clip: u64, a: f64, b: f64) -> Target {
    Target { clip: ClipId(clip), speaker: "Ann".into(), start: sec(a), end: sec(b) }
}

fn word(a: f64, b: f64, text: &str) -> Heard {
    ("Ann".into(), sec(a), sec(b), text.into())
}

#[test]
fn each_word_goes_once_to_the_caption_it_falls_under() {
    let targets = [target(1, 0.0, 2.0), target(2, 2.0, 4.0), target(3, 9.0, 10.0)];
    let heard = [
        word(0.2, 0.6, "안녕"),
        word(1.7, 2.6, "하세요"), // mostly under the second caption
        word(3.0, 3.4, "반가워요"),
        word(4.1, 4.3, "네"), // just after the second caption: still its word
        word(6.0, 6.5, "음"), // between captions, far from both: nobody's
        ("Bob".into(), sec(0.5), sec(0.9), "다른 사람".into()),
    ];
    let texts = assign(&targets, &heard);
    assert_eq!(texts, [(ClipId(1), "안녕".to_string()), (ClipId(2), "하세요 반가워요 네".to_string())], "the third caption heard nothing");
}

/// The demo project with a head-caption template for Ann, two of her captions on its first audio
/// clip (0.5–1.0 s and 3.8–4.6 s into it), and a fake recogniser that hears `words` (seconds from
/// the start of the audio it is given: here the clip's start, as the stretch begins there).
fn session(words: &[(&str, f64, f64)]) -> (Session, Vec<(ClipId, Tick, Tick)>, tempfile::TempDir) {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let r = s.execute("graphics.newText", json!({"text": "Ann", "time": 0, "seconds": 2})).unwrap();
    let clip = r["clip"].as_u64().unwrap();
    let path = dir.path().join(format!("Ann{TEMPLATE_SUFFIX}"));
    s.execute("graphics.template.export", json!({"clip": clip, "name": "Ann head", "path": path.to_string_lossy()})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    s.edit_sequence("test", |q, _, _| {
        for it in q.audio_tracks[0].items.iter_mut().skip(1) {
            it.enabled = false;
        }
        Ok(())
    })
    .unwrap();
    let a1 = s.active_sequence().unwrap().audio_tracks[0].items[0].clone();
    let t = path.to_string_lossy().to_string();
    let at = |x: f64| (a1.start + sec(x)).0;
    let ph = |a: f64, b: f64| json!({"speaker": "Ann", "template": t, "start": at(a), "end": at(b), "text": "(placeholder)"});
    let r = s.execute("captions.placeSpeakerPhrases", json!({"phrases": [ph(0.5, 1.0), ph(3.8, 4.6)]})).unwrap();
    let q = s.active_sequence().unwrap();
    let mut caps: Vec<(ClipId, Tick, Tick)> = r["clips"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let id = ClipId(c["clip"].as_u64().unwrap());
            let (_, it) = q.find_item(id).unwrap();
            (id, it.start, it.end())
        })
        .collect();
    caps.sort_by_key(|c| c.1);
    let mut tr = Transcript { language: "ko".into(), ..Default::default() };
    for (text, a, b) in words {
        tr.words.push(Word::new(*text, sec(*a), sec(*b)));
    }
    tr.normalize();
    s.transcriber = Some(Arc::new(FixedTranscriber { transcript: crate::transcript::to_asr(tr), id: "fixed".into() }));
    (s, caps, dir)
}

fn text(s: &Session, clip: ClipId) -> String {
    let (_, it) = s.active_sequence().unwrap().find_item(clip).unwrap();
    let (ei, param) = text_slot(it).unwrap();
    match &it.effects[ei].params[&param].value {
        ParamValue::Text(t) => t.clone(),
        _ => String::new(),
    }
}

#[test]
fn placed_captions_get_the_words_spoken_under_them() {
    let (mut s, caps, dir) = session(&[("안녕", 0.55, 0.9), ("음", 2.2, 2.4), ("반가워요", 3.9, 4.4)]);
    let before: Vec<(Tick, Tick)> = caps.iter().map(|c| (c.1, c.2)).collect();
    let req = |clips: Option<u64>| {
        let mut p = json!({"speakers": [{"track": "A1", "name": "Ann"}], "templateDir": dir.path().to_string_lossy()});
        if let Some(c) = clips {
            p["clips"] = json!([c]);
        }
        p
    };
    let r = s.execute("captions.fillFromSpeech", req(None)).unwrap();
    assert_eq!(r["filled"], 2, "{r}");
    assert_eq!([text(&s, caps[0].0), text(&s, caps[1].0)], ["안녕", "반가워요"], "the sound between them is nobody's");
    let q = s.active_sequence().unwrap();
    let after: Vec<(Tick, Tick)> = caps.iter().map(|c| q.find_item(c.0).map(|(_, it)| (it.start, it.end())).unwrap()).collect();
    assert_eq!(before, after, "the captions stay where they were put");
    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(text(&s, caps[0].0), "(placeholder)", "one undo step");
    // only the clips named (the fake recogniser hears its words from that caption's stretch on)
    s.execute("captions.fillFromSpeech", req(Some(caps[1].0.0))).unwrap();
    assert_eq!(text(&s, caps[0].0), "(placeholder)", "a caption not named is left alone");
    assert_ne!(text(&s, caps[1].0), "(placeholder)", "the named one is filled");
}

#[test]
fn captions_far_apart_are_heard_as_separate_stretches_with_context() {
    let runs = stretches(&[(sec(10.0), sec(12.0)), (sec(13.0), sec(14.0)), (sec(40.0), sec(41.0))]);
    assert_eq!(runs.len(), 2, "close captions are heard together, far ones apart");
    assert!(runs[0].0 < sec(10.0) && runs[0].1 > sec(14.0) && runs[1].0 < sec(40.0) && runs[1].1 > sec(41.0), "with audio either side");
}
