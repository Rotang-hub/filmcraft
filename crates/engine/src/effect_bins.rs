//! The user's own bins in the Effects panel: named folders of favourite effects, transitions and
//! Color Grading presets, so they are found without searching the whole tree.
//!
//! A bin holds references, not copies: an effect added to a bin stays in its own folder too, and
//! removing it from the bin removes only the reference. Bins are user preferences
//! (`Preferences::effect_bins`), shared by every project.
//!
//! An entry is an effect or transition id (`gaussian_blur`), a Color Grading preset as
//! `lumetri:<name>` or an effect preset (the Presets folder, imported .prfpset presets too) as
//! `preset:<name>`: the same strings the panel drags.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::commands::{CommandSpec, NamedKeys, always, bad};
use crate::{Result, Session};

/// Most bins, and most entries in one bin.
pub const MAX_BINS: usize = 64;
pub const MAX_ENTRIES: usize = 500;
/// Longest bin name, in characters.
pub const MAX_NAME: usize = 64;
const LUMETRI: &str = "lumetri:";

/// One bin of the Effects panel.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EffectBin {
    pub name: String,
    /// Effect ids and `lumetri:<preset>` entries, in the order they were added.
    pub effects: Vec<String>,
}

const PRESET: &str = "preset:";

/// Whether `entry` names something the Effects panel lists.
pub fn entry_exists(s: &Session, entry: &str) -> bool {
    if let Some(name) = entry.strip_prefix(PRESET) {
        return s.presets.find(name).is_some();
    }
    match entry.strip_prefix(LUMETRI) {
        Some(name) => filmcraft_render::lumetri_presets::presets().iter().any(|p| p.name == name),
        None => filmcraft_project::find_effect(entry).is_some(),
    }
}

fn name_p(p: &Value, key: &str, id: &str) -> Result<String> {
    let name = p.get(key).and_then(Value::as_str).map(str::trim).unwrap_or("");
    if name.is_empty() {
        return Err(bad(id, format!("need `{key}`: the bin's name")));
    }
    if name.chars().count() > MAX_NAME {
        return Err(bad(id, format!("a bin name is at most {MAX_NAME} characters")));
    }
    if name.chars().any(char::is_control) {
        return Err(bad(id, "a bin name cannot hold control characters"));
    }
    Ok(name.to_string())
}

/// The bin named (or numbered from 1) by `bin`.
fn bin_index(s: &Session, p: &Value, id: &str) -> Result<usize> {
    let bins = &s.prefs.effect_bins;
    let found = match p.get("bin") {
        Some(Value::String(n)) => bins.iter().position(|b| b.name == n.trim()),
        Some(Value::Number(n)) => n.as_u64().and_then(|k| usize::try_from(k).ok()).and_then(|k| k.checked_sub(1)).filter(|k| *k < bins.len()),
        _ => return Err(bad(id, "need `bin`: a bin's name")),
    };
    found.ok_or_else(|| bad(id, "no such bin"))
}

fn taken(s: &Session, name: &str, except: Option<usize>) -> bool {
    s.prefs.effect_bins.iter().enumerate().any(|(k, b)| Some(k) != except && b.name.to_lowercase() == name.to_lowercase())
}

fn save(s: &mut Session, prefs: crate::autosave::Preferences) -> Result<()> {
    if prefs != s.prefs {
        s.set_prefs(prefs).map_err(|e| crate::EngineError::Other(format!("saving preferences: {e}")))?;
    }
    Ok(())
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    Ok(json!({"bins": s.prefs.effect_bins}))
}

fn new_bin(s: &mut Session, p: &Value) -> Result<Value> {
    const ID: &str = "effects.newBin";
    let name = name_p(p, "name", ID)?;
    if s.prefs.effect_bins.len() >= MAX_BINS {
        return Err(bad(ID, format!("at most {MAX_BINS} bins")));
    }
    if taken(s, &name, None) {
        return Err(bad(ID, format!("a bin named \"{name}\" already exists")));
    }
    let mut prefs = s.prefs.clone();
    prefs.effect_bins.push(EffectBin { name: name.clone(), effects: Vec::new() });
    save(s, prefs)?;
    Ok(json!({"name": name, "bins": s.prefs.effect_bins.len()}))
}

fn rename_bin(s: &mut Session, p: &Value) -> Result<Value> {
    const ID: &str = "effects.renameBin";
    let k = bin_index(s, p, ID)?;
    let name = name_p(p, "name", ID)?;
    if taken(s, &name, Some(k)) {
        return Err(bad(ID, format!("a bin named \"{name}\" already exists")));
    }
    let mut prefs = s.prefs.clone();
    let Some(b) = prefs.effect_bins.get_mut(k) else { return Err(bad(ID, "no such bin")) };
    let old = std::mem::replace(&mut b.name, name.clone());
    save(s, prefs)?;
    Ok(json!({"from": old, "name": name}))
}

fn delete_bin(s: &mut Session, p: &Value) -> Result<Value> {
    const ID: &str = "effects.deleteBin";
    let k = bin_index(s, p, ID)?;
    let mut prefs = s.prefs.clone();
    let b = prefs.effect_bins.remove(k);
    save(s, prefs)?;
    Ok(json!({"deleted": b.name, "entries": b.effects.len()}))
}

fn add(s: &mut Session, p: &Value) -> Result<Value> {
    const ID: &str = "effects.addToBin";
    let k = bin_index(s, p, ID)?;
    let Some(effect) = p.get("effect").and_then(Value::as_str) else { return Err(bad(ID, "need `effect`: an effect id or lumetri:<preset>")) };
    if !entry_exists(s, effect) {
        return Err(bad(ID, format!("no such effect: {effect}")));
    }
    let mut prefs = s.prefs.clone();
    let Some(b) = prefs.effect_bins.get_mut(k) else { return Err(bad(ID, "no such bin")) };
    if b.effects.iter().any(|e| e == effect) {
        return Ok(json!({"bin": b.name, "added": false}));
    }
    if b.effects.len() >= MAX_ENTRIES {
        return Err(bad(ID, format!("a bin holds at most {MAX_ENTRIES} effects")));
    }
    b.effects.push(effect.to_string());
    let name = b.name.clone();
    save(s, prefs)?;
    Ok(json!({"bin": name, "added": true}))
}

fn remove(s: &mut Session, p: &Value) -> Result<Value> {
    const ID: &str = "effects.removeFromBin";
    let k = bin_index(s, p, ID)?;
    let Some(effect) = p.get("effect").and_then(Value::as_str) else { return Err(bad(ID, "need `effect`")) };
    let mut prefs = s.prefs.clone();
    let Some(b) = prefs.effect_bins.get_mut(k) else { return Err(bad(ID, "no such bin")) };
    let before = b.effects.len();
    b.effects.retain(|e| e != effect);
    let removed = b.effects.len() < before;
    save(s, prefs)?;
    Ok(json!({"removed": removed}))
}

fn spec(id: &'static str, label: &'static str, params: &'static str, run: fn(&mut Session, &Value) -> Result<Value>) -> CommandSpec {
    CommandSpec { id, label, menu: &[], shortcut: None, params, enabled: always, run, journal: true, named: NamedKeys::NONE }
}

pub fn commands() -> Vec<CommandSpec> {
    vec![
        spec("effects.bins", "List Custom Effect Bins", "{}", list),
        spec("effects.newBin", "New Custom Bin…", r#"{"name":"자주 쓰는 효과"}"#, new_bin),
        spec("effects.renameBin", "Rename Custom Bin…", r#"{"bin":"name"|1,"name":"new name"}"#, rename_bin),
        spec("effects.deleteBin", "Delete Custom Bin", r#"{"bin":"name"|1}"#, delete_bin),
        spec("effects.addToBin", "Add Effect to Custom Bin", r#"{"bin":"name"|1,"effect":"gaussian_blur"|"lumetri:<preset>"|"preset:<preset>"}"#, add),
        spec("effects.removeFromBin", "Remove Effect from Custom Bin", r#"{"bin":"name"|1,"effect":"gaussian_blur"}"#, remove),
    ]
}

#[cfg(test)]
#[path = "effect_bins_tests.rs"]
mod tests;
