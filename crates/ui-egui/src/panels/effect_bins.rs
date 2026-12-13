//! The user's own bins at the top of the Effects panel (`filmcraft_engine::effect_bins`).
//!
//! Right-click empty space in the effect list asks for a new bin's name. Drag any effect,
//! transition, Color Grading preset or effect preset from the tree onto a bin (its row or anything in it) to add
//! it; it stays in its own folder too. A bin's entries work like the tree's: drag onto a clip,
//! double-click to apply. Right-click a bin to rename or delete it, an entry to remove it.
//!
//! Automation ids: `effects.bin.<name>` (a bin's row), `effects.binItem.<name>.<entry>`,
//! `effects.newBin` (the tree background), `effects.binMenu.new|rename|delete`,
//! `effects.binItemMenu.remove`, `effects.binName` (the name field), `effects.binName.ok|cancel`.

use craft::behavior::DropOperation;
use craft::ui::runtime::drag::{DropMark, DropTarget, DropZone, zone_target};
use egui::{Align2, Rect, Sense, Shape, Stroke, pos2, vec2};
use serde_json::json;

use crate::FilmcraftApp;
use crate::drag::{DragPayload, LUMETRI_PRESET_PREFIX};
use crate::fork_compat::{Tokens, start_drag_effect};

/// Where a tree row at `depth` starts.
fn tree_x(depth: usize) -> f32 {
    6.0 + depth as f32 * 14.0
}

/// A bin as a drop target of dragged effects.
struct BinTarget(Rect);

impl DropTarget<DragPayload> for BinTarget {
    type Drop = String;

    fn accept(&self, payload: &DragPayload, _at: egui::Pos2, _op: DropOperation) -> Option<String> {
        match payload {
            DragPayload::Effect(e) => Some(e.clone()),
            _ => None,
        }
    }

    fn mark(&self, _drop: &String) -> DropMark {
        DropMark::Into(self.0)
    }
}

/// A disclosure triangle at `c`, open or shut.
fn chevron(p: &egui::Painter, c: egui::Pos2, open: bool, color: egui::Color32) {
    let pts = if open {
        vec![pos2(c.x - 4.0, c.y - 2.0), pos2(c.x + 4.0, c.y - 2.0), pos2(c.x, c.y + 3.0)]
    } else {
        vec![pos2(c.x - 2.0, c.y - 4.0), pos2(c.x + 3.0, c.y), pos2(c.x - 2.0, c.y + 4.0)]
    };
    p.add(Shape::convex_polygon(pts, color, Stroke::NONE));
}

/// A small folder at `c`.
fn folder(p: &egui::Painter, c: egui::Pos2, color: egui::Color32) {
    let body = Rect::from_center_size(c + vec2(0.0, 1.0), vec2(13.0, 9.0));
    p.rect_filled(Rect::from_min_size(body.min - vec2(0.0, 2.0), vec2(6.0, 3.0)), 1.0, color);
    p.rect_filled(body, 1.5, color);
}

/// One entry row of a bin: its icon box (`fx`, a slash for a transition, a filled box for a
/// preset) and its name; a drag starts it, as the tree's rows do.
fn entry_row(app: &FilmcraftApp, ui: &mut egui::Ui, t: &Tokens, name: &str, icon: &str, effect: &str) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click_and_drag());
    if resp.hovered() {
        ui.painter().rect_filled(r, 0.0, t.hover);
    }
    let x = r.min.x + tree_x(1) + 30.0;
    let icon_r = Rect::from_center_size(pos2(x - 12.0, r.center().y), vec2(13.0, 13.0));
    match icon {
        "preset" => {
            ui.painter().rect_filled(icon_r, 2.0, t.accent);
        }
        "lumetri" => {
            ui.painter().rect_filled(icon_r, 2.0, t.field_border);
        }
        "transition" => {
            ui.painter().rect_stroke(icon_r, 2.0, Stroke::new(1.0, t.text_dim), egui::StrokeKind::Inside);
            ui.painter().line_segment([icon_r.left_bottom(), icon_r.right_top()], Stroke::new(1.0, t.text_dim));
        }
        _ => {
            ui.painter().rect_stroke(icon_r, 2.0, Stroke::new(1.0, t.text_dim), egui::StrokeKind::Inside);
            ui.painter().text(icon_r.center(), Align2::CENTER_CENTER, "fx", Tokens::ui(8.0), t.text_dim);
        }
    }
    ui.painter().text(pos2(x, r.center().y), Align2::LEFT_CENTER, crate::i18n::t(name), Tokens::ui(12.0), t.text);
    if resp.drag_started_by(egui::PointerButton::Primary) {
        start_drag_effect(ui, &resp, effect, app);
    }
    resp
}

const PRESET: &str = "preset:";

/// What the name dialog is for.
#[derive(Clone, Debug, PartialEq)]
enum Naming {
    New,
    Rename(String),
}

#[derive(Clone, Debug)]
struct Dialog {
    naming: Naming,
    text: String,
    focused: bool,
}

fn dialog_id() -> egui::Id {
    egui::Id::unique("effects-bin-dialog")
}

fn open_dialog(ctx: &egui::Context, naming: Naming, text: String) {
    ctx.data_mut(|d| d.insert_temp(dialog_id(), Some(Dialog { naming, text, focused: false })));
}

fn run(app: &mut FilmcraftApp, cmd: &str, params: serde_json::Value) -> bool {
    match app.session.execute(cmd, params) {
        Ok(_) => true,
        Err(e) => {
            app.ui.status = e.to_string();
            false
        }
    }
}

/// What a bin's entry plays when double-clicked.
pub enum Apply {
    Effect(String),
    Lumetri(String),
    /// An effect preset (`presets.apply`).
    Preset(String),
}

/// The bins, at the top of the tree. A drop of a dragged effect onto a bin adds it there.
pub fn rows(app: &mut FilmcraftApp, ui: &mut egui::Ui, filter: &str) -> Option<Apply> {
    let t = Tokens::of(ui);
    let bins = app.session.prefs.effect_bins.clone();
    let mut apply = None;
    let mut drop_into: Option<(String, String)> = None;
    let mut remove: Option<(String, String)> = None;
    for bin in &bins {
        let label = |e: &str| match (e.strip_prefix(PRESET), e.strip_prefix(LUMETRI_PRESET_PREFIX)) {
            (Some(n), _) => n.rsplit(" ▸ ").next().unwrap_or(n).to_string(),
            (_, Some(n)) => n.to_string(),
            _ => filmcraft_project::find_effect(e).map(|d| d.name.to_string()).unwrap_or_else(|| e.to_string()),
        };
        let shown: Vec<&String> = bin.effects.iter().filter(|e| filter.is_empty() || crate::i18n::matches_query(&label(e), filter)).collect();
        // a bin stays in view while searching, so a found effect can be dragged onto it; it opens
        // when it holds a match
        let key = format!("custom:{}", bin.name);
        let mut open = (!filter.is_empty() && !shown.is_empty()) || app.ui.expanded_fx.contains(&key);
        // The panel's layout measures its body before it draws it, in the same pass: while it
        // measures, the rows only take their room, so their widgets are made (and answer) once.
        if craft::ui::runtime::measure::active(ui.ctx()) {
            let n = 1 + if open { shown.len() } else { 0 };
            ui.allocate_space(vec2(ui.available_width(), 20.0 * n as f32));
            continue;
        }
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click());
        let top = r.min.y;
        if resp.hovered() {
            ui.painter().rect_filled(r, 0.0, t.hover);
        }
        let x = r.min.x + tree_x(0);
        chevron(ui.painter(), pos2(x + 4.0, r.center().y), open, t.text_dim);
        folder(ui.painter(), pos2(x + 18.0, r.center().y), t.focus);
        ui.painter().text(pos2(x + 30.0, r.center().y), Align2::LEFT_CENTER, &bin.name, Tokens::ui(12.0), t.text);
        ui.painter().text(pos2(r.max.x - 8.0, r.center().y), Align2::RIGHT_CENTER, bin.effects.len().to_string(), Tokens::ui(10.5), t.text_dim);
        app.auto.add_response(&format!("effects.bin.{}", bin.name), &resp, &bin.name);
        resp.context_menu(|ui| {
            let b = ui.button(tl!("Rename…"));
            app.auto.add_response("effects.binMenu.rename", &b, "Rename…");
            if b.clicked() {
                open_dialog(ui.ctx(), Naming::Rename(bin.name.clone()), bin.name.clone());
                ui.close();
            }
            let b = ui.button(tl!("Delete Bin"));
            app.auto.add_response("effects.binMenu.delete", &b, "Delete Bin");
            if b.clicked() {
                remove = Some((bin.name.clone(), String::new()));
                ui.close();
            }
        });
        if resp.clicked() {
            if open {
                app.ui.expanded_fx.retain(|k| *k != key);
            } else {
                app.ui.expanded_fx.push(key.clone());
            }
            open = !open || (!filter.is_empty() && !shown.is_empty());
        }
        if open {
            for e in shown {
                if let Some(name) = e.strip_prefix(PRESET) {
                    // an effect preset: drag onto a clip, double-click applies it
                    let resp = entry_row(app, ui, &t, &label(e), "preset", e);
                    app.auto.add_response(&format!("effects.binItem.{}.{e}", bin.name), &resp, name);
                    if resp.double_clicked() {
                        apply = Some(Apply::Preset(name.to_string()));
                    }
                    resp.context_menu(|ui| {
                        let b = ui.button(tl!("Remove from Bin"));
                        app.auto.add_response("effects.binItemMenu.remove", &b, "Remove from Bin");
                        if b.clicked() {
                            remove = Some((bin.name.clone(), e.clone()));
                            ui.close();
                        }
                    });
                    continue;
                }
                let resp = match e.strip_prefix(LUMETRI_PRESET_PREFIX) {
                    Some(name) => {
                        let resp = entry_row(app, ui, &t, name, "lumetri", e);
                        if resp.double_clicked() {
                            apply = Some(Apply::Lumetri(name.to_string()));
                        }
                        app.auto.add_response(&format!("effects.binItem.{}.{e}", bin.name), &resp, name);
                        resp
                    }
                    None => {
                        let Some(d) = filmcraft_project::find_effect(e) else { continue };
                        let transition = matches!(d.kind, filmcraft_project::EffectKind::VideoTransition | filmcraft_project::EffectKind::AudioTransition);
                        let resp = entry_row(app, ui, &t, d.name, if transition { "transition" } else { "effect" }, d.id);
                        app.auto.add_response(&format!("effects.binItem.{}.{}", bin.name, d.id), &resp, d.name);
                        if resp.double_clicked() {
                            apply = Some(Apply::Effect(d.id.to_string()));
                        }
                        resp
                    }
                };
                resp.context_menu(|ui| {
                    let b = ui.button(tl!("Remove from Bin"));
                    app.auto.add_response("effects.binItemMenu.remove", &b, "Remove from Bin");
                    if b.clicked() {
                        remove = Some((bin.name.clone(), e.clone()));
                        ui.close();
                    }
                });
            }
        }
        // the bin and everything shown in it take a drop
        let area = Rect::from_min_max(pos2(r.min.x, top), pos2(r.max.x, ui.min_rect().max.y.max(r.max.y)));
        let zone = DropZone::new(ui.layer_id(), area);
        if let Some(effect) = zone_target::<DragPayload, _>(ui, ui.scope_id().with(("effects-bin-drop", &bin.name)), zone, &BinTarget(area)) {
            drop_into = Some((bin.name.clone(), effect));
        }
    }
    if let Some((bin, effect)) = drop_into
        && run(app, "effects.addToBin", json!({"bin": bin, "effect": effect}))
    {
        let key = format!("custom:{bin}");
        if !app.ui.expanded_fx.contains(&key) {
            app.ui.expanded_fx.push(key);
        }
        app.ui.status = tlf!("Added to \"{bin}\"", bin = bin);
    }
    match remove {
        Some((bin, e)) if e.is_empty() => {
            run(app, "effects.deleteBin", json!({"bin": bin}));
        }
        Some((bin, e)) => {
            run(app, "effects.removeFromBin", json!({"bin": bin, "effect": e}));
        }
        None => {}
    }
    apply
}

/// Right-click on the effect list's empty space: ask for a new bin's name.
pub fn new_bin(ctx: &egui::Context) {
    open_dialog(ctx, Naming::New, tl!("My Effects").to_string());
}

/// The name dialog of a new or renamed bin.
pub fn dialog(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let Some(mut d) = ctx.data(|x| x.get_temp::<Option<Dialog>>(dialog_id())).flatten() else { return };
    let title = match d.naming {
        Naming::New => tl!("New Custom Bin"),
        Naming::Rename(_) => tl!("Rename Custom Bin"),
    };
    let mut close = false;
    let mut done = false;
    egui::Window::new(title).id(dialog_id()).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
        ui.label(tl!("Bin name"));
        let mut out = egui::TextEdit::singleline(&mut d.text).desired_width(260.0).show(ui);
        let r = out.response.clone();
        app.auto.add_response("effects.binName", &r, tl!("Bin name"));
        if !d.focused {
            // the suggested name is selected, so typing replaces it
            r.request_focus();
            let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(d.text.chars().count()));
            out.state.cursor.set_char_range(Some(all));
            out.state.store(ui.ctx(), r.id);
            d.focused = true;
        }
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            done = true;
        }
        ui.horizontal(|ui| {
            let ok = ui.add_enabled(!d.text.trim().is_empty(), egui::Button::new(tl!("OK")));
            app.auto.add_response("effects.binName.ok", &ok, tl!("OK"));
            if ok.clicked() {
                done = true;
            }
            let cancel = ui.button(tl!("Cancel"));
            app.auto.add_response("effects.binName.cancel", &cancel, tl!("Cancel"));
            if cancel.clicked() {
                close = true;
            }
        });
    });
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        close = true;
    }
    if done && !d.text.trim().is_empty() {
        let ok = match &d.naming {
            Naming::New => run(app, "effects.newBin", json!({"name": d.text})),
            Naming::Rename(old) => run(app, "effects.renameBin", json!({"bin": old, "name": d.text})),
        };
        // a refused name (taken, too long) keeps the dialog open with the reason in the status bar
        close = ok;
        if ok && let Naming::New = d.naming {
            let key = format!("custom:{}", d.text.trim());
            if !app.ui.expanded_fx.contains(&key) {
                app.ui.expanded_fx.push(key);
            }
        }
    }
    ctx.data_mut(|x| x.insert_temp(dialog_id(), if close { None } else { Some(d) }));
}
