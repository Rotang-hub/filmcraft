//! Fork feature: fill captions already placed on the timeline with what was said under them.
//!
//! The user lays out head captions (where they sit and how long they stay up) and leaves the
//! words to the speech recogniser. `captions.fillFromSpeech` finds, for every template caption
//! (all of them, or the clips named), whose caption it is (the person whose name its template or
//! clip name carries, from the same "who speaks on each audio track" list as
//! `captions.bySpeaker`), transcribes that person's track around the captions, and writes the
//! words heard under each caption into its text property. Nothing else about the caption
//! changes; it is one undo step.
//!
//! **Accuracy.** The recogniser hears whole stretches of speech, not each caption's few seconds
//! on their own: captions less than [`JOIN_GAP`] apart are transcribed together, with
//! [`PAD`] of audio either side, so every word has the sentence around it. Each word then goes to
//! the one caption it overlaps most (a word is never written twice); a word just outside every
//! caption goes to the nearest caption within [`SNAP`], and words further out (speech the user
//! left uncaptioned, or anything the recogniser imagines in the padding) are left out.
//!
//! The work splits like `captions.bySpeaker` so a host can transcribe off the UI thread:
//! [`plan`] (needs the session), [`transcribe_plan`] (pure, `Send`), [`assign`], then
//! `captions.setTexts` with the texts.
//!
//! Kept in its own file so upstream FilmCraft updates rarely touch it.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use craft_asr::transcribe::Transcriber;
use filmcraft_project::keyframe::{Param, ParamValue};
use filmcraft_project::{ClipId, TrackId, TrackItem};
use filmcraft_time::Tick;

use crate::commands::{CommandSpec, bad, has_seq, str_p};
use crate::speaker_captions::{self as sc, AudioJob};
use crate::{EngineError, Result, Session};

/// Audio heard either side of a run of captions (seconds), so the first and last words have
/// context and are not cut.
pub const PAD: f64 = 1.5;
/// Captions closer than this (seconds) are transcribed as one stretch.
pub const JOIN_GAP: f64 = 8.0;
/// A word this close (seconds) outside every caption still goes to the nearest one.
pub const SNAP: f64 = 0.35;

/// A caption to fill: the clip, whose caption it is, and when it is up.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub clip: ClipId,
    pub speaker: String,
    pub start: Tick,
    pub end: Tick,
}

/// What to transcribe and which captions it fills.
#[derive(Clone, Default)]
pub struct Plan {
    pub targets: Vec<Target>,
    /// Stretches of each person's audio around their captions.
    pub jobs: Vec<AudioJob>,
    /// Captions whose person is not in the list (left as they are).
    pub unknown: Vec<ClipId>,
}

/// The template graphic's text property (effect index, parameter), as the spell check uses it.
fn text_slot(it: &TrackItem) -> Option<(usize, String)> {
    let link = it.graphic.as_ref()?.template.as_ref()?;
    let c = link.controls.iter().find(|c| c.kind == filmcraft_project::gtemplate::ControlKind::Text)?;
    let ei = it.effects.iter().position(|e| filmcraft_project::graphic::is_layer(e) && filmcraft_project::gtemplate::layer_uid(e) == c.layer)?;
    Some((ei, c.param.clone()))
}

/// Whose caption `it` is, among `names`: the longest name its template's name or the clip's
/// name starts with (followed by a space, `_`, `:` or nothing). With one name, every caption.
fn speaker_of<'a>(it: &TrackItem, names: &'a [String]) -> Option<&'a String> {
    if names.len() == 1 {
        return names.first();
    }
    let template = it.graphic.as_ref().and_then(|g| g.template.as_ref()).map(|l| l.name.as_str()).unwrap_or_default();
    let starts = |text: &str, name: &str| text.strip_prefix(name).is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '_', ':']));
    names.iter().filter(|n| starts(template, n) || starts(&it.name, n)).max_by_key(|n| n.chars().count())
}

/// Runs of `ranges` (sorted by start) less than [`JOIN_GAP`] apart, each widened by [`PAD`].
fn stretches(ranges: &[(Tick, Tick)]) -> Vec<(Tick, Tick)> {
    let (pad, gap) = (Tick::from_seconds_f64(PAD), Tick::from_seconds_f64(JOIN_GAP));
    let mut out: Vec<(Tick, Tick)> = Vec::new();
    for &(a, b) in ranges {
        let (a, b) = ((a - pad).max(Tick::ZERO), b + pad);
        match out.last_mut() {
            Some(last) if a - last.1 < gap => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// The captions to fill (`clips`, or every template caption of the sequence) and the audio to
/// hear for them, from `speakers` (track, name, template).
pub fn plan(s: &Session, speakers: &[(TrackId, String, String)], clips: Option<&[ClipId]>) -> Result<Plan> {
    let q = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let names: Vec<String> = speakers.iter().map(|x| x.1.clone()).collect();
    let mut plan = Plan::default();
    for t in &q.video_tracks {
        for it in t.items.iter().filter(|i| clips.is_none_or(|c| c.contains(&i.id))) {
            if text_slot(it).is_none() {
                continue;
            }
            match speaker_of(it, &names) {
                Some(sp) => plan.targets.push(Target { clip: it.id, speaker: sp.clone(), start: it.start, end: it.end() }),
                None => plan.unknown.push(it.id),
            }
        }
    }
    plan.targets.sort_by_key(|t| (t.start, t.end, t.clip));
    // each person's whole-clip jobs, cut to the stretches around their captions
    for (track, name, template) in speakers {
        let mine: Vec<(Tick, Tick)> = plan.targets.iter().filter(|t| t.speaker == *name).map(|t| (t.start, t.end)).collect();
        if mine.is_empty() {
            continue;
        }
        let wanted = stretches(&mine);
        for clip in sc::audio_jobs(s, &[(*track, name.clone(), template.clone())])? {
            let clip_end = clip.seq_start + Tick::from_seconds_f64(clip.media_len.seconds() / clip.speed);
            for &(a, b) in &wanted {
                let (a, b) = (a.max(clip.seq_start), b.min(clip_end));
                if b <= a {
                    continue;
                }
                let mut job = clip.clone();
                job.media_in = clip.media_in + Tick::from_seconds_f64((a - clip.seq_start).seconds() * clip.speed);
                job.media_len = Tick::from_seconds_f64((b - a).seconds() * clip.speed);
                job.seq_start = a;
                plan.jobs.push(job);
            }
        }
    }
    Ok(plan)
}

/// A word heard: whose, when on the timeline, and the text.
pub type Heard = (String, Tick, Tick, String);

/// Transcribe a plan's audio (`progress(job, jobs, fraction)` returning false cancels). Runs
/// without the session (for a worker thread).
pub fn transcribe_plan(
    t: &dyn Transcriber,
    jobs: &[AudioJob],
    language: Option<&str>,
    progress: &mut dyn FnMut(usize, usize, f32) -> bool,
) -> Result<Vec<Heard>> {
    let opts = sc::options(language);
    let mut out = Vec::new();
    for (i, job) in jobs.iter().enumerate() {
        if !progress(i, jobs.len(), 0.0) {
            return Err(EngineError::Other("cancelled".into()));
        }
        for (a, b, text) in sc::job_words(t, job, &opts, &mut |f| progress(i, jobs.len(), f))? {
            out.push((job.speaker.clone(), a, b, text));
        }
    }
    Ok(out)
}

/// Each target's text: the words of its person it overlaps most, or (outside every caption) the
/// nearest within [`SNAP`]; captions that heard nothing are left out.
pub fn assign(targets: &[Target], heard: &[Heard]) -> Vec<(ClipId, String)> {
    let snap = Tick::from_seconds_f64(SNAP);
    let mut words: BTreeMap<ClipId, Vec<(Tick, &str)>> = BTreeMap::new();
    for (speaker, a, b, text) in heard {
        let (a, b) = (*a, (*b).max(*a));
        let mine = targets.iter().filter(|t| t.speaker == *speaker);
        let overlap = |t: &Target| (b.min(t.end) - a.max(t.start)).0;
        let best = mine.clone().filter(|t| overlap(t) > 0 || (a == b && a >= t.start && a < t.end)).max_by_key(|t| (overlap(t), std::cmp::Reverse(t.start)));
        let best = best.or_else(|| {
            let dist = |t: &Target| if b <= t.start { t.start - b } else { a - t.end };
            mine.filter(|t| dist(t) <= snap).min_by_key(|t| dist(t))
        });
        if let Some(t) = best {
            words.entry(t.clip).or_default().push((a, text.as_str()));
        }
    }
    targets
        .iter()
        .filter_map(|t| {
            let mut w = words.remove(&t.clip)?;
            w.sort_by_key(|x| x.0);
            let text = w.iter().map(|x| x.1.trim()).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" ");
            (!text.is_empty()).then_some((t.clip, text))
        })
        .collect()
}

/// Write `texts` (clip, text) into the captions' text properties, one undo step. Returns how
/// many changed.
pub fn set_texts(s: &mut Session, texts: Vec<(ClipId, String)>) -> Result<usize> {
    let wanted: BTreeMap<ClipId, String> = texts.into_iter().filter(|(_, t)| !t.trim().is_empty()).collect();
    if wanted.is_empty() {
        return Ok(0);
    }
    s.edit_sequence("Fill Captions from Speech", move |q, _, _| {
        let mut changed = 0usize;
        for t in q.video_tracks.iter_mut() {
            for it in t.items.iter_mut() {
                let Some(new) = wanted.get(&it.id) else { continue };
                let Some((ei, param)) = text_slot(it) else { continue };
                let Some(e) = it.effects.get_mut(ei) else { continue };
                if matches!(e.params.get(&param).map(|p| &p.value), Some(ParamValue::Text(t)) if t == new) {
                    continue;
                }
                e.params.insert(param, Param::new(ParamValue::Text(new.clone())));
                if let Some((sp, _)) = it.name.split_once(": ") {
                    it.name = format!("{sp}: {new}");
                }
                changed += 1;
            }
        }
        Ok(changed)
    })
}

fn clips_p(p: &Value) -> Option<Vec<ClipId>> {
    p.get("clips").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_u64).map(ClipId).collect())
}

fn fill_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let speakers = sc::speakers_p(s, p)?;
    let clips = clips_p(p);
    let plan = plan(s, &speakers, clips.as_deref())?;
    if plan.targets.is_empty() {
        return Err(bad("captions.fillFromSpeech", "no head captions of the named people to fill"));
    }
    let t = crate::transcript::transcriber_for(s, p)?;
    let heard = transcribe_plan(&*t, &plan.jobs, str_p(p, "language"), &mut |_, _, _| true)?;
    let texts = assign(&plan.targets, &heard);
    let filled = texts.len();
    let changed = set_texts(s, texts)?;
    Ok(
        json!({"captions": plan.targets.len(), "filled": filled, "changed": changed, "silent": plan.targets.len() - filled, "unknownSpeaker": plan.unknown.len()}),
    )
}

fn set_texts_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let list = p.get("texts").and_then(Value::as_array).ok_or_else(|| bad("captions.setTexts", "need `texts`: [{clip, text}]"))?;
    let texts: Vec<(ClipId, String)> =
        list.iter().filter_map(|v| Some((ClipId(v.get("clip")?.as_u64()?), v.get("text")?.as_str()?.trim().to_string()))).collect();
    let changed = set_texts(s, texts)?;
    Ok(json!({"changed": changed}))
}

pub fn commands() -> Vec<CommandSpec> {
    let spec = |id, label, params, run| CommandSpec {
        id,
        label,
        menu: &[],
        shortcut: None,
        params,
        enabled: has_seq,
        run,
        journal: true,
        named: crate::commands::NamedKeys::NONE,
    };
    vec![
        spec(
            "captions.fillFromSpeech",
            "Fill Captions from Speech",
            r#"{"speakers":[{"track":"A4","name":"라스","template":path|name?}],"templateDir":path?,"clips":[id]? (default: every head caption),"model":"whisper-small"?,"language":"ko"|"auto"?}"#,
            fill_cmd,
        ),
        spec("captions.setTexts", "Set Caption Texts", r#"{"texts":[{"clip":id,"text":str}]}"#, set_texts_cmd),
    ]
}

#[cfg(test)]
#[path = "caption_fill_tests.rs"]
mod tests;
