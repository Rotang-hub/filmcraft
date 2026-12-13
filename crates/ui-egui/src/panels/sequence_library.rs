//! Fork: the Sequence Library panel (Window ▸ Sequence Library): sequences kept outside any
//! project (`filmcraft_engine::sequence_library`), saved from one project and brought into
//! another as often as needed.
//!
//! **Save Selection** saves the sequence selected in the Project panel, or the adjustment layer
//! clip or nested clip selected on the timeline, or the open sequence, under a name typed in the
//! panel. A sequence entry can be put **Into Project** (a bin named after it) or **Placed** at the
//! playhead as a nested clip; an adjustment layer entry is placed at the playhead with its effects.
//! Entries can be renamed or deleted.
//!
//! Automation ids: `seqlib.save`, `seqlib.saveName`, `seqlib.saveConfirm`, `seqlib.saveCancel`,
//! `seqlib.entry.<n>.insert`, `.place`, `.rename`, `.delete`, `.renameName`, `.renameConfirm`,
//! `.deleteConfirm`.
//!
//! Kept in its own file so upstream FilmCraft updates rarely touch it.

use std::time::{Duration, Instant};

use egui::{Rect, RichText, vec2};
use filmcraft_engine::sequence_library;
use serde_json::{Value, json};

use crate::FilmcraftApp;

/// How long the list is kept before the folder is read again.
const REFRESH: Duration = Duration::from_secs(3);

#[derive(Clone, PartialEq)]
enum Editing {
    None,
    /// Naming a new entry; `exists` once saving found the name taken. `what` names what to save
    /// (`clip` or `item`; null: the engine's choice from the selection).
    Save {
        name: String,
        exists: bool,
        what: Value,
    },
    Rename {
        entry: String,
        name: String,
    },
    Delete {
        entry: String,
    },
}

#[derive(Clone)]
struct State {
    list: Vec<Value>,
    read: Option<Instant>,
    editing: Editing,
}

impl Default for State {
    fn default() -> Self {
        Self { list: Vec::new(), read: None, editing: Editing::None }
    }
}

fn state_id() -> egui::Id {
    egui::Id::unique("filmcraft-sequence-library")
}

fn refresh(app: &mut FilmcraftApp, st: &mut State) {
    st.list = app.session.execute("seqlib.list", json!({})).ok().and_then(|v| v["entries"].as_array().cloned()).unwrap_or_default();
    st.read = Some(Instant::now());
}

/// The name the save field starts with: the adjustment layer clip or sequence that would be saved.
fn suggested_name(app: &FilmcraftApp) -> String {
    let s = &app.session;
    let seq_selected = s.state.project_selection.iter().any(|i| s.project.item(*i).is_some_and(|x| x.as_sequence().is_some()));
    if !seq_selected
        && let Some(q) = s.active_sequence()
        && let Some(it) = s
            .state
            .selection
            .iter()
            .filter_map(|c| q.find_item(*c))
            .map(|x| x.1)
            .find(|it| s.project.item(it.item).is_some_and(|i| matches!(i.kind, filmcraft_project::ItemKind::AdjustmentLayer { .. })))
    {
        return if it.name.trim().is_empty() { s.project.item(it.item).map(|i| i.name.clone()).unwrap_or_default() } else { it.name.clone() };
    }
    let seq_name = |id: filmcraft_project::ItemId| s.project.item(id).filter(|i| i.as_sequence().is_some()).map(|i| i.name.clone());
    s.state
        .project_selection
        .iter()
        .find_map(|i| seq_name(*i))
        .or_else(|| s.active_sequence().and_then(|q| s.state.selection.iter().filter_map(|c| q.find_item(*c)).find_map(|(_, it)| seq_name(it.item))))
        .or_else(|| s.state.active_sequence.and_then(seq_name))
        .unwrap_or_default()
}

/// Show the panel with the save field open, named after what would be saved (Clip and Sequence
/// menus' Save to Sequence Library…).
pub(crate) fn begin_save(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let name = suggested_name(app);
    open_save(app, ctx, name, Value::Null);
}

/// What the clip menu's Save to Sequence Library… saves: the first adjustment layer or nested
/// sequence of `clips`, as its name and the `seqlib.save` params naming it.
pub(crate) fn save_target(app: &FilmcraftApp, clips: &[&filmcraft_project::TrackItem]) -> Option<(String, Value)> {
    let pr = &app.session.project;
    clips.iter().find_map(|c| {
        let it = pr.item(c.item)?;
        let named = |fallback: &str| if c.name.trim().is_empty() { fallback.to_string() } else { c.name.clone() };
        match it.kind {
            filmcraft_project::ItemKind::AdjustmentLayer { .. } => Some((named(&it.name), json!({"clip": c.id.0}))),
            filmcraft_project::ItemKind::Sequence(_) => Some((it.name.clone(), json!({"item": c.item.0}))),
            _ => None,
        }
    })
}

/// Save to Sequence Library… from a menu: `params` naming a clip (`clip`) or a sequence (`item`)
/// from the clip menu, else what the selection holds.
pub(crate) fn begin_save_with(app: &mut FilmcraftApp, ctx: &egui::Context, params: &Value) {
    let what = json!({"clip": params.get("clip"), "item": params.get("item")});
    let named = |app: &FilmcraftApp| -> Option<String> {
        if let Some(c) = params.get("clip").and_then(Value::as_u64) {
            let q = app.session.active_sequence()?;
            let it = q.find_item(filmcraft_project::ClipId(c))?.1;
            return save_target(app, &[it]).map(|x| x.0);
        }
        let i = params.get("item").and_then(Value::as_u64)?;
        app.session.project.item(filmcraft_project::ItemId(i)).map(|x| x.name.clone())
    };
    match named(app) {
        Some(name) => {
            let what = Value::Object(what.as_object().cloned().unwrap_or_default().into_iter().filter(|(_, v)| !v.is_null()).collect());
            open_save(app, ctx, name, what);
        }
        None => begin_save(app, ctx),
    }
}

fn open_save(app: &mut FilmcraftApp, ctx: &egui::Context, name: String, what: Value) {
    app.show_panel(crate::dock::PanelKind::SequenceLibrary);
    ctx.data_mut(|d| {
        let mut st = d.get_temp::<State>(state_id()).unwrap_or_default();
        st.editing = Editing::Save { name, exists: false, what };
        d.insert_temp(state_id(), st);
    });
}

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let t = crate::fork_compat::Tokens::of(ui);
    let mut st = ui.ctx().data(|d| d.get_temp::<State>(state_id())).unwrap_or_default();
    if st.read.is_none_or(|r| r.elapsed() > REFRESH) {
        refresh(app, &mut st);
    }
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 6.0))));
    let ui = &mut child;
    ui.label(
        RichText::new(tl!(
            "Sequences and adjustment layers kept for any project: an intro, an outro, a nested title, a color look. Everything they use comes along."
        ))
        .small()
        .color(t.text_dim),
    );
    ui.add_space(4.0);
    save_row(app, ui, &mut st);
    ui.add_space(4.0);
    ui.separator();
    if st.list.is_empty() {
        ui.label(
            RichText::new(tl!(
                "The library is empty. Select a sequence in the Project panel, or an adjustment layer or nested clip on the timeline, and save it here."
            ))
            .small()
            .color(t.text_dim),
        );
    }
    egui::ScrollArea::vertical().id_salt("seqlib-scroll").auto_shrink([false, false]).show(ui, |ui| {
        for (i, e) in st.list.clone().iter().enumerate() {
            entry_row(app, ui, &mut st, i, e, &t);
        }
    });
    ui.ctx().data_mut(|d| d.insert_temp(state_id(), st));
}

fn save_row(app: &mut FilmcraftApp, ui: &mut egui::Ui, st: &mut State) {
    match st.editing.clone() {
        Editing::Save { mut name, exists, what } => {
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(180.0).hint_text(tl!("Name")));
                app.auto.add_response("seqlib.saveName", &r, tl!("Name"));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let label = if exists { tl!("Replace") } else { tl!("Save") };
                let ok = ui.button(label);
                app.auto.add_response("seqlib.saveConfirm", &ok, label);
                let cancel = ui.button(tl!("Cancel"));
                app.auto.add_response("seqlib.saveCancel", &cancel, tl!("Cancel"));
                st.editing = Editing::Save { name: name.clone(), exists, what: what.clone() };
                if cancel.clicked() {
                    st.editing = Editing::None;
                } else if ok.clicked() || enter {
                    let mut req = if what.is_object() { what.clone() } else { json!({}) };
                    req["name"] = json!(name);
                    req["overwrite"] = json!(exists);
                    match app.session.execute("seqlib.save", req) {
                        Ok(v) => {
                            app.ui.status = tlf!("Saved \"{name}\" to the Sequence Library", name = v["name"].as_str().unwrap_or(""));
                            st.editing = Editing::None;
                            refresh(app, st);
                        }
                        Err(e) if e.to_string().contains("already has") => {
                            app.ui.status = tlf!("\"{name}\" is already in the library: Replace overwrites it", name = name);
                            st.editing = Editing::Save { name, exists: true, what };
                        }
                        Err(e) => app.ui.status = e.to_string(),
                    }
                }
            });
            if exists {
                ui.label(
                    RichText::new(tl!("An entry with this name exists: Replace overwrites it, or type another name."))
                        .small()
                        .color(crate::fork_compat::Tokens::of(ui).text),
                );
            }
        }
        _ => {
            let can = app.session.is_enabled("seqlib.save");
            let r = ui.add_enabled(can, egui::Button::new(tl!("Save Selection…"))).on_disabled_hover_text(tl!(
                "Select a sequence in the Project panel, or an adjustment layer or nested clip on the timeline, or open a sequence"
            ));
            app.auto.add_response("seqlib.save", &r, tl!("Save Selection…"));
            if r.clicked() {
                st.editing = Editing::Save { name: suggested_name(app), exists: false, what: Value::Null };
            }
        }
    }
}

fn entry_row(app: &mut FilmcraftApp, ui: &mut egui::Ui, st: &mut State, i: usize, e: &Value, t: &crate::fork_compat::Tokens) {
    let name = e["name"].as_str().unwrap_or("").to_string();
    let id = |k: &str| format!("seqlib.entry.{i}.{k}");
    ui.add_space(4.0);
    ui.label(RichText::new(&name).strong());
    let adjustment = e["kind"] == "adjustmentLayer";
    let info = if e["unreadable"].as_bool().unwrap_or(false) {
        tl!("can't be read").to_string()
    } else if adjustment {
        tlf!("Adjustment layer · {length}", length = clock(e["seconds"].as_f64().unwrap_or(0.0)))
    } else {
        tlf!("{length} · {n} sequences", length = clock(e["seconds"].as_f64().unwrap_or(0.0)), n = e["sequences"].as_u64().unwrap_or(0))
    };
    ui.label(RichText::new(info).small().color(t.text_dim));
    match st.editing.clone() {
        Editing::Rename { entry, name: mut new } if entry == name => {
            ui.horizontal(|ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut new).desired_width(160.0));
                app.auto.add_response(&id("renameName"), &r, tl!("Name"));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let ok = ui.button(tl!("Rename"));
                app.auto.add_response(&id("renameConfirm"), &ok, tl!("Rename"));
                let cancel = ui.button(tl!("Cancel"));
                st.editing = Editing::Rename { entry: entry.clone(), name: new.clone() };
                if cancel.clicked() {
                    st.editing = Editing::None;
                } else if ok.clicked() || enter {
                    match app.session.execute("seqlib.rename", json!({"name": entry, "to": new})) {
                        Ok(_) => {
                            st.editing = Editing::None;
                            refresh(app, st);
                        }
                        Err(e) => app.ui.status = e.to_string(),
                    }
                }
            });
        }
        Editing::Delete { entry } if entry == name => {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tl!("Delete from the library?")).color(t.text));
                let ok = ui.button(tl!("Delete"));
                app.auto.add_response(&id("deleteConfirm"), &ok, tl!("Delete"));
                if ui.button(tl!("Cancel")).clicked() {
                    st.editing = Editing::None;
                }
                if ok.clicked() {
                    if let Err(e) = app.session.execute("seqlib.delete", json!({"name": entry})) {
                        app.ui.status = e.to_string();
                    }
                    st.editing = Editing::None;
                    refresh(app, st);
                }
            });
        }
        _ => {
            ui.horizontal(|ui| {
                if !adjustment {
                    let r = ui
                        .small_button(tl!("Into Project"))
                        .on_hover_text(tl!("Adds the sequence and everything it uses to this project, in a bin named after it"));
                    app.auto.add_response(&id("insert"), &r, tl!("Into Project"));
                    if r.clicked() {
                        insert(app, &name, false);
                    }
                }
                let can_place = sequence_library::can_place(&app.session);
                let tip = if adjustment {
                    tl!("Puts a new adjustment layer with these effects at the playhead, above the clips there")
                } else {
                    tl!("Adds it to the project and puts it on the timeline at the playhead, as a nested clip")
                };
                let r = ui.add_enabled(can_place, egui::Button::new(tl!("Place at Playhead")).small()).on_hover_text(tip);
                app.auto.add_response(&id("place"), &r, tl!("Place at Playhead"));
                if r.clicked() {
                    insert(app, &name, true);
                }
                let r = ui.small_button(tl!("Rename"));
                app.auto.add_response(&id("rename"), &r, tl!("Rename"));
                if r.clicked() {
                    st.editing = Editing::Rename { entry: name.clone(), name: name.clone() };
                }
                let r = ui.small_button(tl!("Delete"));
                app.auto.add_response(&id("delete"), &r, tl!("Delete"));
                if r.clicked() {
                    st.editing = Editing::Delete { entry: name.clone() };
                }
            });
        }
    }
}

fn insert(app: &mut FilmcraftApp, name: &str, place: bool) {
    let mut req = json!({"name": name, "place": place});
    if place {
        req["time"] = json!(app.session.playhead().0);
    }
    match app.session.execute("seqlib.insert", req) {
        Ok(_) => {
            app.ui.status = if place { tlf!("Placed \"{name}\" at the playhead", name = name) } else { tlf!("Added \"{name}\" to the project", name = name) }
        }
        Err(e) => app.ui.status = e.to_string(),
    }
}
