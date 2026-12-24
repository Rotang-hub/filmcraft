//! Fork: keyframes on characters of a text layer ([`filmcraft_project::char_keys`]), for the
//! Properties panel and for automation.
//!
//! Every command takes the target `graphics.setCharStyle` takes (`clip`, `layer`, characters
//! `start..end`) and is one undo step. `props` are character properties (`size`, `fill_color`,
//! `stroke_color`, `stroke_width`, `stroke2_color`, `stroke2_width`, `tracking`, `baseline_shift`);
//! the times in `keyframes` are media times, as in `effects.moveKeyframes`.
//!
//! | Command | |
//! |---|---|
//! | `graphics.charAnimation` | the stopwatch: keyframes on (one at the playhead) or off |
//! | `graphics.charKeyframe` | add a keyframe at the playhead, or remove the one there |
//! | `graphics.moveCharKeyframes` | move or copy keyframes by a timeline delta, inside the clip |
//! | `graphics.deleteCharKeyframes` | delete keyframes |
//! | `graphics.setCharInterpolation` | how the change after a keyframe runs |
//!
//! `graphics.setCharStyle` on characters whose property has keyframes sets one at the playhead.

use std::collections::BTreeSet;

use filmcraft_project::char_keys::{ANIMATABLE, animate, edit_keys, params_in, runs_of, set_key, set_runs};
use filmcraft_project::{ClipId, EffectInstance, Interpolation, Keyframe, Param, StyleRun, TrackItem, graphic};
use filmcraft_time::Tick;
use serde_json::{Value, json};

use crate::commands::{CommandSpec, bad, bool_p, has_seq, interpolation_p, parse_interpolation, str_p, time_p, u64_p};
use crate::{Result, Session};

/// The most keyframes one command takes.
const MAX_KEYS: usize = 4096;

/// A character property by name: its parameter id, or as `graphics.setCharStyle` names it.
fn prop_id(name: &str) -> Option<&'static str> {
    let name = match name {
        "color" | "fill" => "fill_color",
        "fontSize" => "size",
        other => other,
    };
    let plain = |s: &str| s.replace('_', "").to_ascii_lowercase();
    ANIMATABLE.into_iter().find(|id| plain(id) == plain(name))
}

/// The keyframes a command names: property and media time.
type Keys = Vec<(&'static str, Tick)>;

fn keys_p(p: &Value, cmd: &str) -> Result<Keys> {
    let list = p.get("keyframes").and_then(Value::as_array).filter(|a| !a.is_empty() && a.len() <= MAX_KEYS);
    let list = list.ok_or_else(|| bad(cmd, "need `keyframes`: [{prop, time}] (1 to 4096)"))?;
    let key = |v: &Value| Some((prop_id(v.get("prop")?.as_str()?)?, Tick(v.get("time")?.as_i64()?)));
    let keys: Option<Keys> = list.iter().map(key).collect();
    keys.ok_or_else(|| bad(cmd, "a keyframe is {prop, time}, `time` in media ticks"))
}

fn props_p(p: &Value, cmd: &str) -> Result<Vec<&'static str>> {
    let list = p.get("props").and_then(Value::as_array).filter(|a| !a.is_empty()).ok_or_else(|| bad(cmd, "need `props`"))?;
    list.iter()
        .map(|v| v.as_str().and_then(prop_id).ok_or_else(|| bad(cmd, format!("{v} is not a character property that can have keyframes: {ANIMATABLE:?}"))))
        .collect()
}

fn ids(keys: &Keys) -> Vec<&'static str> {
    let ids: BTreeSet<&'static str> = keys.iter().map(|k| k.0).collect();
    ids.into_iter().collect()
}

/// What a command edits: the text layer, its characters, and the times.
struct At<'a> {
    e: &'a EffectInstance,
    range: (usize, usize),
    /// Media time of the playhead (or of the command's `time`), kept inside the clip.
    mt: Tick,
    /// First and last media time shown, and how fast (and which way) the clip plays its media.
    span: (Tick, Tick, f64),
}

fn span(it: &TrackItem, frame: Tick) -> (Tick, Tick, f64) {
    let last = (it.end() - frame).max(it.start);
    let (a, b) = (it.moving_source_time_at(it.start), it.moving_source_time_at(last));
    (a, b, it.speed.abs() * if it.reverse { -1.0 } else { 1.0 })
}

/// Runs `f` on the target of `p` and stores the character styles it returns.
fn edit<R>(s: &mut Session, p: &Value, cmd: &'static str, label: &str, f: impl FnOnce(At<'_>) -> Result<(Vec<StyleRun>, R)>) -> Result<(ClipId, usize, R)> {
    let clip = crate::graphics::target_clip(s, p).ok_or_else(|| bad(cmd, "no graphic clip"))?;
    let (layer, ei) = crate::graphics::layer_effect_index(s, clip, p)?;
    let at = time_p(s, p, "").unwrap_or_else(|| s.playhead());
    let (start, end) = (u64_p(p, "start").map(|v| v as usize), u64_p(p, "end").map(|v| v as usize));
    let out = s.edit_sequence(label, |q, _, _| {
        let frame = q.settings.frame_rate.frame_duration();
        let (_, it) = q.find_item_mut(clip).ok_or(filmcraft_edit::EditError::NoItem(clip))?;
        let mt = it.effect_time_at(at.clamp(it.start, (it.end() - Tick(1)).max(it.start)));
        let span = span(it, frame);
        let e = it.effects.get_mut(ei).filter(|e| e.effect == graphic::TEXT_LAYER).ok_or_else(|| bad(cmd, "the layer is not a text layer"))?;
        let n = graphic::text_chars(e, mt);
        let range = (start.unwrap_or(0).min(n), end.unwrap_or(n).min(n));
        if range.0 >= range.1 {
            return Err(bad(cmd, "empty character range"));
        }
        let (runs, out) = f(At { e, range, mt, span })?;
        set_runs(e, runs);
        Ok(out)
    })?;
    Ok((clip, layer, out))
}

fn keys_json(keys: &Keys) -> Value {
    keys.iter().map(|(id, t)| json!({"prop": id, "time": t.0})).collect()
}

fn animation_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "graphics.charAnimation";
    let props = props_p(p, CMD)?;
    let interp = str_p(p, "interp").map_or(Interpolation::Linear, parse_interpolation);
    let on = bool_p(p, "on");
    let (clip, layer, on) = edit(s, p, CMD, "Toggle Animation", |at| {
        let animated = props.iter().any(|id| !params_in(runs_of(at.e), at.range, id).is_empty());
        let on = on.unwrap_or(!animated);
        Ok((animate(at.e, at.range, &props, on, at.mt, interp), on))
    })?;
    Ok(json!({"clip": clip.0, "layer": layer, "on": on}))
}

fn keyframe_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "graphics.charKeyframe";
    let props = props_p(p, CMD)?;
    let interp = str_p(p, "interp").map_or(Interpolation::Linear, parse_interpolation);
    let (clip, layer, (added, mt)) = edit(s, p, CMD, "Add/Remove Keyframe", |at| {
        let here = |q: &Param| q.keyframes.iter().any(|k| k.time == at.mt);
        let remove = props.iter().any(|id| params_in(runs_of(at.e), at.range, id).into_iter().any(here));
        if remove {
            let runs = edit_keys(at.e, at.range, &props, at.mt, |_, q| {
                q.remove_keyframe_at(at.mt);
            });
            return Ok((runs, (false, at.mt)));
        }
        // characters without keyframes start theirs here; the others get one with what shows here
        let mut e = at.e.clone();
        let runs = animate(&e, at.range, &props, true, at.mt, interp);
        set_runs(&mut e, runs);
        let runs = edit_keys(&e, at.range, &props, at.mt, |_, q| {
            let v = q.value_at(at.mt);
            set_key(q, at.mt, v);
        });
        Ok((runs, (true, at.mt)))
    })?;
    Ok(json!({"clip": clip.0, "layer": layer, "added": added, "mediaTime": mt.0}))
}

/// `delta` kept to what lets every key of `keys` stay inside the clip, so they keep their distances.
fn reach(keys: &Keys, (a, b, speed): (Tick, Tick, f64), delta: i64, cmd: &str) -> Result<i64> {
    let (mut low, mut high) = (i64::MIN, i64::MAX);
    for (_, t) in keys {
        if *t < a.min(b) || *t > a.max(b) || !speed.is_finite() || speed == 0.0 {
            return Err(bad(cmd, "keyframe is outside the visible clip range"));
        }
        let (to_a, to_b) = ((a - *t).0 as f64 / speed, (b - *t).0 as f64 / speed);
        low = low.max(to_a.min(to_b).ceil() as i64);
        high = high.min(to_a.max(to_b).floor() as i64);
    }
    Ok(if low > high { 0 } else { delta.clamp(low, high) })
}

fn move_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "graphics.moveCharKeyframes";
    let keys = keys_p(p, CMD)?;
    let delta = p.get("delta").and_then(Value::as_i64).ok_or_else(|| bad(CMD, "need `delta` in timeline ticks"))?;
    let copy = bool_p(p, "copy").unwrap_or(false);
    let (clip, layer, (delta, keys)) = edit(s, p, CMD, if copy { "Copy Keyframes" } else { "Move Keyframes" }, |at| {
        let delta = reach(&keys, at.span, delta, CMD)?;
        let shift = Tick((delta as f64 * at.span.2).round() as i64);
        let runs = edit_keys(at.e, at.range, &ids(&keys), at.mt, |id, q| {
            let picked = |k: &Keyframe| keys.iter().any(|(i, t)| *i == id && *t == k.time);
            let moved: Vec<Keyframe> = q.keyframes.iter().filter(|k| picked(k)).map(|k| Keyframe { time: k.time + shift, ..k.clone() }).collect();
            q.keyframes.retain(|k| (copy || !picked(k)) && !moved.iter().any(|m| m.time == k.time));
            q.keyframes.extend(moved);
            q.keyframes.sort_by_key(|k| k.time);
        });
        Ok((runs, (delta, keys.iter().map(|(id, t)| (*id, *t + shift)).collect::<Keys>())))
    })?;
    Ok(json!({"clip": clip.0, "layer": layer, "delta": delta, "keyframes": keys_json(&keys)}))
}

fn delete_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "graphics.deleteCharKeyframes";
    let keys = keys_p(p, CMD)?;
    let (clip, layer, removed) = edit(s, p, CMD, "Delete Keyframes", |at| {
        let mut removed = 0usize;
        let runs = edit_keys(at.e, at.range, &ids(&keys), at.mt, |id, q| {
            removed += keys.iter().filter(|(k, t)| *k == id && q.remove_keyframe_at(*t)).count();
        });
        if removed == 0 {
            return Err(bad(CMD, "keyframe does not exist"));
        }
        Ok((runs, removed))
    })?;
    Ok(json!({"clip": clip.0, "layer": layer, "removed": removed}))
}

fn interpolation_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "graphics.setCharInterpolation";
    let keys = keys_p(p, CMD)?;
    let kind = interpolation_p(p);
    let (clip, layer, changed) = edit(s, p, CMD, "Keyframe Interpolation", |at| {
        let mut changed = 0usize;
        let runs = edit_keys(at.e, at.range, &ids(&keys), at.mt, |id, q| {
            for k in q.keyframes.iter_mut().filter(|k| keys.iter().any(|(i, t)| *i == id && *t == k.time)) {
                k.interp = kind;
                changed += 1;
            }
        });
        if changed == 0 {
            return Err(bad(CMD, "keyframe does not exist"));
        }
        Ok((runs, changed))
    })?;
    Ok(json!({"clip": clip.0, "layer": layer, "changed": changed}))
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
            "graphics.charAnimation",
            "Toggle Animation",
            r#"{"clip":id?,"layer":n?,"start":n,"end":n (characters),"props":["size"|"fill_color"|"stroke_color"|"stroke_width"|"stroke2_color"|"stroke2_width"|"tracking"|"baseline_shift"],"on":bool? (default: the other state),"interp":"linear|bezier|autoBezier|continuousBezier|hold|easeIn|easeOut"?,"time":ticks?}"#,
            animation_cmd,
        ),
        spec(
            "graphics.charKeyframe",
            "Add/Remove Keyframe",
            r#"{"clip":id?,"layer":n?,"start":n,"end":n,"props":[str],"time":ticks? (default: the playhead),"interp":str? (of a property's first keyframe)}"#,
            keyframe_cmd,
        ),
        spec(
            "graphics.moveCharKeyframes",
            "Move Keyframes",
            r#"{"clip":id?,"layer":n?,"start":n,"end":n,"keyframes":[{"prop":str,"time":mediaTicks}],"delta":timelineTicks,"copy":bool?}"#,
            move_cmd,
        ),
        spec(
            "graphics.deleteCharKeyframes",
            "Delete Keyframes",
            r#"{"clip":id?,"layer":n?,"start":n,"end":n,"keyframes":[{"prop":str,"time":mediaTicks}]}"#,
            delete_cmd,
        ),
        spec(
            "graphics.setCharInterpolation",
            "Keyframe Interpolation",
            r#"{"clip":id?,"layer":n?,"start":n,"end":n,"keyframes":[{"prop":str,"time":mediaTicks}],"interpolation":"linear|bezier|autoBezier|continuousBezier|hold|easeIn|easeOut"}"#,
            interpolation_cmd,
        ),
    ]
}

#[cfg(test)]
#[path = "char_keys_tests.rs"]
mod tests;
