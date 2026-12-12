//! Fork: the Sequence Library (`seqlib.*`): sequences (an intro, an outro, a nested lower third)
//! kept outside any project and brought into whichever project needs them.
//!
//! **Saving** (`seqlib.save`) writes a sequence with everything it uses (the sequences nested in
//! it, its media, graphics, captions, effects and keyframes) to `<name>.fcproj` in the library
//! folder beside the preferences, media paths written in full so the entry works from any project.
//!
//! **Inserting** (`seqlib.insert`) reads an entry back into the open project as one undo step:
//! its items get new ids, the references between them (nested sequences, multicam angles, merged
//! clips, subclips, script takes) follow, and they go in a bin named after the entry. Media the
//! project already has (the same file) is used as it is rather than imported twice. With `place`
//! the sequence is also put on the timeline at the playhead, as a nested clip.
//!
//! Kept in its own file so upstream updates rarely touch it.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};

use filmcraft_project::{BinEntry, BinId, ItemId, ItemKind, MediaRef, Project};

use crate::commands::{CommandSpec, NamedKeys, always, bad, has_seq};
use crate::{EngineError, Result, Session};

/// The library folder's name, beside the preferences.
pub const DIR: &str = "Sequence Library";
const EXTENSION: &str = "fcproj";
const MAX_NAME: usize = 80;
const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;

/// The library folder (None: no preferences folder, as in tests without one).
pub fn dir(s: &Session) -> Option<PathBuf> {
    s.prefs_path.as_ref().and_then(|p| p.parent()).map(|d| d.join(DIR))
}

fn need_dir(s: &Session, cmd: &str) -> Result<PathBuf> {
    dir(s).ok_or_else(|| bad(cmd, "there is no preferences folder to keep the library in"))
}

/// A name usable as a file name: trimmed, the characters files can't hold replaced.
pub fn clean_name(name: &str) -> Option<String> {
    let n: String = name
        .trim()
        .chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { '_' } else { c })
        .take(MAX_NAME)
        .collect();
    let n = n.trim().trim_end_matches('.').to_string();
    (!n.is_empty() && n != "." && n != "..").then_some(n)
}

fn file_of(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.{EXTENSION}"))
}

/// One library entry.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub modified: u64,
}

/// The entries, by name.
pub fn entries(s: &Session) -> Vec<Entry> {
    let Some(d) = dir(s) else { return Vec::new() };
    let Ok(rd) = std::fs::read_dir(&d) else { return Vec::new() };
    let mut out: Vec<Entry> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case(EXTENSION)) && p.is_file())
        .map(|p| {
            let modified = std::fs::metadata(&p)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as u64);
            Entry { name: p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(), path: p, modified }
        })
        .collect();
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

fn entry_path(s: &Session, cmd: &str, name: &str) -> Result<PathBuf> {
    let d = need_dir(s, cmd)?;
    let name = clean_name(name).ok_or_else(|| bad(cmd, "need a `name`"))?;
    let p = file_of(&d, &name);
    if !p.is_file() {
        return Err(bad(cmd, format!("no library entry named \"{name}\"")));
    }
    Ok(p)
}

/// Read an entry's project.
pub fn load(path: &Path) -> Result<Project> {
    let meta = std::fs::metadata(path).map_err(|e| EngineError::Other(format!("{}: {e}", path.display())))?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(EngineError::Other(format!("{}: too large for a library entry", path.display())));
    }
    let bytes = std::fs::read(path).map_err(|e| EngineError::Other(format!("{}: {e}", path.display())))?;
    let mut p = filmcraft_format::decode(&bytes).map_err(|e| EngineError::Other(format!("{}: {e}", path.display())))?.project;
    crate::doc_path::absolutize(&mut p, path.to_str());
    Ok(p)
}

/// The sequences of `p` that no other sequence of it uses: an entry's own sequence.
fn top_sequences(p: &Project) -> Vec<ItemId> {
    let used: BTreeSet<ItemId> =
        p.items.values().filter_map(|i| i.as_sequence()).flat_map(|q| q.all_tracks().flat_map(|t| t.items.iter().map(|c| c.item))).collect();
    p.items.iter().filter(|(id, it)| it.as_sequence().is_some() && !used.contains(id)).map(|(id, _)| *id).collect()
}

/// The sequence an entry was saved from: its top sequence (the one named like the entry when
/// there are several).
pub fn root_of(p: &Project) -> Option<ItemId> {
    let tops = top_sequences(p);
    tops.iter().copied().find(|id| p.item(*id).is_some_and(|i| i.name == p.name)).or_else(|| tops.first().copied())
}

/// The sequence to save: `item`, else the first sequence selected in the Project panel, else the
/// nested sequence of a selected timeline clip, else the open sequence.
fn sequence_to_save(s: &Session, p: &Value) -> Result<ItemId> {
    let is_seq = |id: ItemId| s.project.item(id).is_some_and(|i| i.as_sequence().is_some());
    if let Some(v) = p.get("item") {
        let id = ItemId(v.as_u64().ok_or_else(|| bad("seqlib.save", "`item` must be an id"))?);
        return if is_seq(id) { Ok(id) } else { Err(bad("seqlib.save", "`item` is not a sequence")) };
    }
    if let Some(id) = s.state.project_selection.iter().copied().find(|i| is_seq(*i)) {
        return Ok(id);
    }
    if let Some(q) = s.active_sequence()
        && let Some(id) = s.state.selection.iter().filter_map(|c| q.find_item(*c)).map(|(_, it)| it.item).find(|i| is_seq(*i))
    {
        return Ok(id);
    }
    s.state
        .active_sequence
        .filter(|i| is_seq(*i))
        .ok_or_else(|| bad("seqlib.save", "select a sequence (in the Project panel, or a nested clip on the timeline), or open one"))
}

fn save_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let id = sequence_to_save(s, p)?;
    let seq_name = s.project.item(id).map(|i| i.name.clone()).unwrap_or_default();
    let name = clean_name(p.get("name").and_then(Value::as_str).unwrap_or(&seq_name)).ok_or_else(|| bad("seqlib.save", "need a `name`"))?;
    let d = need_dir(s, "seqlib.save")?;
    let path = file_of(&d, &name);
    let overwrite = p.get("overwrite").and_then(Value::as_bool).unwrap_or(false);
    if path.exists() && !overwrite {
        return Err(bad("seqlib.save", format!("the library already has \"{name}\" (pass overwrite: true to replace it)")));
    }
    let keep = crate::project_tools::closure(&s.project, &[id]);
    let mut sub = crate::doc_path::resolved_project(&crate::project_tools::project_subset(&s.project, &keep), |x| s.media.follow(x));
    sub.name = name.clone();
    sub.root.name = name.clone();
    // the saved sequence takes the entry's name, so it is found again when the file holds several
    if let Some(it) = sub.items.get_mut(&id) {
        it.name = name.clone();
    }
    std::fs::create_dir_all(&d).map_err(|e| EngineError::Other(format!("{}: {e}", d.display())))?;
    let ps = path.to_string_lossy().to_string();
    s.services.write_file(&ps, &filmcraft_format::encode(&sub, false)).map_err(|e| EngineError::Other(format!("{ps}: {e}")))?;
    let sequences = keep.iter().filter(|i| sub.item(**i).is_some_and(|x| x.as_sequence().is_some())).count();
    Ok(json!({"name": name, "path": ps, "items": keep.len(), "sequences": sequences, "replaced": overwrite}))
}

fn media_path(kind: &ItemKind) -> Option<&str> {
    match kind {
        ItemKind::Media(m) => match &m.media {
            MediaRef::File { path } => Some(path.as_str()),
            _ => None,
        },
        _ => None,
    }
}

fn same_file(a: &str, b: &str) -> bool {
    let norm = |x: &str| x.replace('\\', "/");
    if cfg!(windows) || (a.len() > 1 && a.as_bytes()[1] == b':') { norm(a).eq_ignore_ascii_case(&norm(b)) } else { norm(a) == norm(b) }
}

/// `kind` with its references to other items mapped through `map`.
fn remap_kind(kind: &ItemKind, map: &HashMap<ItemId, ItemId>) -> ItemKind {
    let m = |i: ItemId| map.get(&i).copied().unwrap_or(i);
    match kind {
        ItemKind::Sequence(q) => {
            let mut q = (**q).clone();
            for t in q.all_tracks_mut() {
                for c in &mut t.items {
                    c.item = m(c.item);
                }
            }
            if let Some(mc) = &mut q.multicam {
                for cam in &mut mc.cameras {
                    cam.source = cam.source.map(m);
                }
            }
            if let Some(mg) = &mut q.merged {
                mg.video.iter_mut().chain(mg.audio.iter_mut()).for_each(|i| *i = m(*i));
            }
            ItemKind::Sequence(Arc::new(q))
        }
        ItemKind::Subclip { .. } => {
            let mut k = kind.clone();
            if let ItemKind::Subclip { parent, .. } = &mut k {
                *parent = m(*parent);
            }
            k
        }
        ItemKind::Script(doc) => {
            let mut doc = (**doc).clone();
            for take in doc.slates.iter_mut().flat_map(|s| s.takes.iter_mut()) {
                take.source = take.source.map(m);
            }
            ItemKind::Script(Arc::new(doc))
        }
        other => other.clone(),
    }
}

/// What an insertion did.
pub struct Inserted {
    pub root: ItemId,
    pub bin: BinId,
    pub added: Vec<ItemId>,
    pub reused: usize,
}

/// Put `lib` into `pr` under a new bin `bin_name`: new ids, references followed, media `pr`
/// already has used as it is.
pub fn merge(pr: &mut Project, lib: &Project, bin_name: &str) -> Result<Inserted> {
    let root = root_of(lib).ok_or_else(|| EngineError::Other("the library entry holds no sequence".into()))?;
    // ids the entry keeps inside its sequences (clips, tracks, markers) stay below new ones
    pr.next_id = pr.next_id.max(lib.max_id().saturating_add(1));
    if pr.next_id > Project::MAX_NEXT_ID {
        return Err(EngineError::Other("the project has run out of ids".into()));
    }
    let existing: Vec<(String, ItemId)> = pr.items.iter().filter_map(|(id, it)| media_path(&it.kind).map(|p| (p.to_string(), *id))).collect();
    let mut map: HashMap<ItemId, ItemId> = HashMap::new();
    let mut fresh: Vec<ItemId> = Vec::new();
    let mut reused = 0;
    for (id, it) in &lib.items {
        if let Some(path) = media_path(&it.kind)
            && let Some((_, have)) = existing.iter().find(|(p, _)| same_file(p, path))
        {
            map.insert(*id, *have);
            reused += 1;
            continue;
        }
        map.insert(*id, ItemId(pr.alloc_id()));
        fresh.push(*id);
    }
    for id in &fresh {
        let Some(it) = lib.items.get(id) else { continue };
        let nid = map[id];
        let mut copy = it.clone();
        copy.id = nid;
        copy.kind = remap_kind(&it.kind, &map);
        pr.items.insert(nid, copy);
        if let Some(t) = lib.transcripts.get(id) {
            pr.transcripts.insert(nid, t.clone());
        }
        if let Some(n) = lib.narrations.get(id) {
            pr.narrations.insert(nid, n.clone());
        }
        if let Some(g) = lib.source_graphics.get(id) {
            pr.source_graphics.insert(nid, g.clone());
        }
    }
    // the entry's bins, under one bin named after it
    let bin = pr.add_bin(bin_name, None);
    fn copy_bin(pr: &mut Project, from: &filmcraft_project::Bin, into: BinId, map: &HashMap<ItemId, ItemId>, fresh: &BTreeSet<ItemId>) {
        for c in &from.children {
            match c {
                BinEntry::Item(i) if fresh.contains(i) => {
                    if let Some(b) = pr.root.find_bin_mut(into) {
                        b.children.push(BinEntry::Item(map[i]));
                    }
                }
                BinEntry::Item(_) => {}
                BinEntry::Bin(sub) => {
                    let nb = pr.add_bin(&sub.name, Some(into));
                    copy_bin(pr, sub, nb, map, fresh);
                }
            }
        }
    }
    let fresh_set: BTreeSet<ItemId> = fresh.iter().copied().collect();
    copy_bin(pr, &lib.root, bin, &map, &fresh_set);
    // sub-bins left empty (all their media reused) go
    if let Some(b) = pr.root.find_bin_mut(bin) {
        fn prune(b: &mut filmcraft_project::Bin) {
            b.children.retain_mut(|c| match c {
                BinEntry::Bin(x) => {
                    prune(x);
                    !x.children.is_empty()
                }
                BinEntry::Item(_) => true,
            });
        }
        prune(b);
    }
    Ok(Inserted { root: map[&root], bin, added: fresh.iter().map(|i| map[i]).collect(), reused })
}

fn insert_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let name = p.get("name").and_then(Value::as_str).ok_or_else(|| bad("seqlib.insert", "need a `name`"))?.to_string();
    let path = entry_path(s, "seqlib.insert", &name)?;
    let lib = load(&path)?;
    let bin_name = path.file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or(name);
    let done = s.edit(&format!("Insert \"{bin_name}\" from the Sequence Library"), |pr, st| {
        let r = merge(pr, &lib, &bin_name)?;
        st.project_selection = vec![r.root];
        Ok(r)
    })?;
    let mut out = json!({"item": done.root.0, "bin": done.bin.0, "items": done.added.iter().map(|i| i.0).collect::<Vec<_>>(), "reusedMedia": done.reused});
    if p.get("place").and_then(Value::as_bool).unwrap_or(false) {
        let mut req = json!({"item": done.root.0});
        for k in ["time", "track"] {
            if let Some(v) = p.get(k) {
                req[k] = v.clone();
            }
        }
        out["placed"] = s.execute("timeline.place", req)?;
    }
    Ok(out)
}

fn list_cmd(s: &mut Session, _: &Value) -> Result<Value> {
    let list: Vec<Value> = entries(s)
        .into_iter()
        .map(|e| {
            let info = load(&e.path).ok().and_then(|p| {
                let root = root_of(&p)?;
                let q = p.item(root)?.as_sequence()?;
                let sequences = p.items.values().filter(|i| i.as_sequence().is_some()).count();
                Some(json!({"duration": q.duration().0, "seconds": q.duration().seconds(), "sequences": sequences, "items": p.items.len()}))
            });
            let mut v = json!({"name": e.name, "path": e.path.to_string_lossy(), "modified": e.modified});
            match info {
                Some(i) => v.as_object_mut().into_iter().for_each(|o| o.extend(i.as_object().cloned().unwrap_or_default())),
                None => v["unreadable"] = json!(true),
            }
            v
        })
        .collect();
    Ok(json!({"folder": dir(s).map(|d| d.to_string_lossy().to_string()), "entries": list}))
}

fn delete_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let name = p.get("name").and_then(Value::as_str).unwrap_or("");
    let path = entry_path(s, "seqlib.delete", name)?;
    std::fs::remove_file(&path).map_err(|e| EngineError::Other(format!("{}: {e}", path.display())))?;
    Ok(json!({"deleted": name}))
}

fn rename_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let name = p.get("name").and_then(Value::as_str).unwrap_or("");
    let from = entry_path(s, "seqlib.rename", name)?;
    let to_name = clean_name(p.get("to").and_then(Value::as_str).unwrap_or("")).ok_or_else(|| bad("seqlib.rename", "need the new name `to`"))?;
    let to = file_of(&need_dir(s, "seqlib.rename")?, &to_name);
    if to.exists() && !same_file(&to.to_string_lossy(), &from.to_string_lossy()) {
        return Err(bad("seqlib.rename", format!("the library already has \"{to_name}\"")));
    }
    // the entry's sequence carries the entry's name
    let mut lib = load(&from)?;
    let root = root_of(&lib);
    lib.name = to_name.clone();
    lib.root.name = to_name.clone();
    if let Some(it) = root.and_then(|r| lib.items.get_mut(&r)) {
        it.name = to_name.clone();
    }
    let ts = to.to_string_lossy().to_string();
    s.services.write_file(&ts, &filmcraft_format::encode(&lib, false)).map_err(|e| EngineError::Other(format!("{ts}: {e}")))?;
    if !same_file(&ts, &from.to_string_lossy()) {
        std::fs::remove_file(&from).map_err(|e| EngineError::Other(format!("{}: {e}", from.display())))?;
    }
    Ok(json!({"name": to_name}))
}

fn spec(
    id: &'static str,
    label: &'static str,
    menu: &'static [&'static str],
    params: &'static str,
    enabled: fn(&Session) -> std::result::Result<(), String>,
    run: fn(&mut Session, &Value) -> Result<Value>,
    journal: bool,
) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, params, enabled, run, journal, named: NamedKeys::NONE }
}

fn can_save(s: &Session) -> std::result::Result<(), String> {
    sequence_to_save(s, &json!({})).map(|_| ()).map_err(|e| e.to_string())
}

pub fn commands() -> Vec<CommandSpec> {
    vec![
        spec("seqlib.save", "Save to Sequence Library…", &["Sequence"], r#"{"item":id?,"name":str?,"overwrite":bool?}"#, can_save, save_cmd, false),
        spec("seqlib.list", "Sequence Library", &[], "{}", always, list_cmd, false),
        spec("seqlib.insert", "Insert from Sequence Library", &[], r#"{"name":str,"place":bool?,"time":ticks?,"track":"V1"?}"#, always, insert_cmd, true),
        spec("seqlib.delete", "Delete from Sequence Library", &[], r#"{"name":str}"#, always, delete_cmd, false),
        spec("seqlib.rename", "Rename in Sequence Library", &[], r#"{"name":str,"to":str}"#, always, rename_cmd, false),
    ]
}

/// Whether placing needs an open sequence (for the panel's Place button).
pub fn can_place(s: &Session) -> bool {
    has_seq(s).is_ok()
}

#[cfg(test)]
#[path = "sequence_library_tests.rs"]
mod tests;
