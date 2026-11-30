//! The user's own bins at the top of the Effects panel (`filmcraft_engine::effect_bins`).
//!
//! Right-click empty space in the panel ▸ New Custom Bin… asks for a name. Drag any effect,
//! transition, Color Grading preset or effect preset from the tree onto a bin (its row or anything in it) to add
//! it; it stays in its own folder too. A bin's entries work like the tree's: drag onto a clip,
//! double-click to apply. Right-click a bin to rename or delete it, an entry to remove it.
//!
//! Automation ids: `effects.bin.<name>` (a bin's row), `effects.binItem.<name>.<entry>`,
//! `effects.newBin` (the tree background), `effects.binMenu.new|rename|delete`,
//! `effects.binItemMenu.remove`, `effects.binName` (the name field), `effects.binName.ok|cancel`.

use egui::{Align2, Rect, Sense, pos2, vec2};
use serde_json::json;

use crate::FilmcraftApp;
use crate::icons::{self, Icon};
use crate::theme::Tokens;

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
    let t = app.tokens;
    let bins = app.session.prefs.effect_bins.clone();
    let dragged = crate::panels::dragged_effect(ui);
    let released = ui.input(|i| i.pointer.any_released());
    let pointer = ui.input(|i| i.pointer.interact_pos());
    let mut apply = None;
    let mut drop_into: Option<(String, String)> = None;
    let mut remove: Option<(String, String)> = None;
    for bin in &bins {
        let label = |e: &str| match (e.strip_prefix(PRESET), e.strip_prefix(crate::panels::LUMETRI_PRESET_PREFIX)) {
            (Some(n), _) => n.rsplit(" ▸ ").next().unwrap_or(n).to_string(),
            (_, Some(n)) => n.to_string(),
            _ => filmcraft_project::find_effect(e).map(|d| d.name.to_string()).unwrap_or_else(|| e.to_string()),
        };
        let shown: Vec<&String> = bin.effects.iter().filter(|e| filter.is_empty() || crate::i18n::matches_query(&label(e), filter)).collect();
        // a bin stays in view while searching, so a found effect can be dragged onto it; it opens
        // when it holds a match
        let key = format!("custom:{}", bin.name);
        let mut open = (!filter.is_empty() && !shown.is_empty()) || app.ui.expanded_fx.contains(&key);
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click());
        let top = r.min.y;
        if resp.hovered() {
            ui.painter().rect_filled(r, 0.0, t.hover);
        }
        let x = r.min.x + crate::panels::effects::tree_x(0);
        icons::paint(
            ui.painter(),
            Rect::from_center_size(pos2(x + 4.0, r.center().y), vec2(10.0, 10.0)),
            if open { Icon::ChevronDown } else { Icon::ChevronRight },
            t.text_dim,
        );
        icons::paint(ui.painter(), Rect::from_center_size(pos2(x + 18.0, r.center().y), vec2(13.0, 13.0)), Icon::Folder, t.focus);
        ui.painter().text(pos2(x + 30.0, r.center().y), Align2::LEFT_CENTER, &bin.name, Tokens::ui(12.0), t.text);
        ui.painter().text(pos2(r.max.x - 8.0, r.center().y), Align2::RIGHT_CENTER, bin.effects.len().to_string(), Tokens::ui(10.5), t.text_dim);
        app.auto.add(&format!("effects.bin.{}", bin.name), r, &bin.name);
        resp.context_menu(|ui| {
            let b = ui.button(tl!("Rename…"));
            app.auto.add("effects.binMenu.rename", b.rect, "Rename…");
            if b.clicked() {
                open_dialog(ui.ctx(), Naming::Rename(bin.name.clone()), bin.name.clone());
                ui.close();
            }
            let b = ui.button(tl!("Delete Bin"));
            app.auto.add("effects.binMenu.delete", b.rect, "Delete Bin");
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
                    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click_and_drag());
                    if resp.hovered() {
                        ui.painter().rect_filled(r, 0.0, t.hover);
                    }
                    let x = r.min.x + crate::panels::effects::tree_x(1) + 30.0;
                    icons::paint(ui.painter(), Rect::from_center_size(pos2(x - 12.0, r.center().y), vec2(13.0, 13.0)), Icon::Sparkle, t.accent);
                    ui.painter().text(pos2(x, r.center().y), Align2::LEFT_CENTER, crate::i18n::t(&label(e)), Tokens::ui(12.0), t.text);
                    app.auto.add(&format!("effects.binItem.{}.{e}", bin.name), r, name);
                    if resp.drag_started_by(egui::PointerButton::Primary) {
                        crate::panels::start_drag_effect(ui, e);
                    }
                    if resp.double_clicked() {
                        apply = Some(Apply::Preset(name.to_string()));
                    }
                    resp.context_menu(|ui| {
                        let b = ui.button(tl!("Remove from Bin"));
                        app.auto.add("effects.binItemMenu.remove", b.rect, "Remove from Bin");
                        if b.clicked() {
                            remove = Some((bin.name.clone(), e.clone()));
                            ui.close();
                        }
                    });
                    continue;
                }
                let resp = match e.strip_prefix(crate::panels::LUMETRI_PRESET_PREFIX) {
                    Some(name) => {
                        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click_and_drag());
                        if resp.hovered() {
                            ui.painter().rect_filled(r, 0.0, t.hover);
                        }
                        let x = r.min.x + crate::panels::effects::tree_x(1) + 30.0;
                        let icon_r = Rect::from_center_size(pos2(x - 12.0, r.center().y), vec2(13.0, 13.0));
                        ui.painter().rect_filled(icon_r, 2.0, t.field_border);
                        ui.painter().text(pos2(x, r.center().y), Align2::LEFT_CENTER, crate::i18n::t(name), Tokens::ui(12.0), t.text);
                        if resp.drag_started_by(egui::PointerButton::Primary) {
                            crate::panels::start_drag_lumetri_preset(ui, name);
                        }
                        if resp.double_clicked() {
                            apply = Some(Apply::Lumetri(name.to_string()));
                        }
                        app.auto.add(&format!("effects.binItem.{}.{e}", bin.name), r, name);
                        resp
                    }
                    None => {
                        let Some(d) = filmcraft_project::find_effect(e) else { continue };
                        let resp = crate::panels::effects::effect_row(app, ui, d, 1, &format!("effects.binItem.{}", bin.name));
                        if resp.double_clicked() {
                            apply = Some(Apply::Effect(d.id.to_string()));
                        }
                        resp
                    }
                };
                resp.context_menu(|ui| {
                    let b = ui.button(tl!("Remove from Bin"));
                    app.auto.add("effects.binItemMenu.remove", b.rect, "Remove from Bin");
                    if b.clicked() {
                        remove = Some((bin.name.clone(), e.clone()));
                        ui.close();
                    }
                });
            }
        }
        // the bin and everything shown in it take a drop
        let area = Rect::from_min_max(pos2(r.min.x, top), pos2(r.max.x, ui.min_rect().max.y.max(r.max.y)));
        if let (Some(effect), Some(p)) = (&dragged, pointer)
            && area.contains(p)
        {
            ui.painter().rect_stroke(area, 2.0, egui::Stroke::new(1.5, t.focus), egui::StrokeKind::Inside);
            if released {
                drop_into = Some((bin.name.clone(), effect.clone()));
            }
        }
    }
    if let Some((bin, effect)) = drop_into {
        crate::panels::clear_drag(ui);
        if run(app, "effects.addToBin", json!({"bin": bin, "effect": effect})) {
            let key = format!("custom:{bin}");
            if !app.ui.expanded_fx.contains(&key) {
                app.ui.expanded_fx.push(key);
            }
            app.ui.status = tlf!("Added to \"{bin}\"", bin = bin);
        }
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

/// The tree's background (`body`, under every row): right-click empty space ▸ New Custom Bin….
/// Registered before the rows, so a row on top keeps its own clicks and menus.
pub fn background(app: &mut FilmcraftApp, ui: &mut egui::Ui, body: Rect) {
    let resp = ui.interact(body, egui::Id::unique("effects-tree-background"), Sense::click());
    app.auto.add("effects.newBin", body, "New Custom Bin…");
    resp.context_menu(|ui| {
        let b = ui.button(tl!("New Custom Bin…"));
        app.auto.add("effects.binMenu.new", b.rect, "New Custom Bin…");
        if b.clicked() {
            open_dialog(ui.ctx(), Naming::New, tl!("My Effects").to_string());
            ui.close();
        }
    });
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
