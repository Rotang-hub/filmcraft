//! Fork fix: in the Project panel's Icon view, a card dragged onto a bin's card moves into that
//! bin.
//!
//! The Icon view's grid treats a drag of its own cards as a reorder (allowed in User Order only)
//! and, outside User Order, reports no drop onto a bin card, so the clip stayed where it was. The
//! List view nests by drop already. This watches the drag the bin reports each pass and, on the
//! pass its button is released over a bin card the drag does not carry, moves the dragged entries
//! there with `project.moveToBin` (one undo step), as the List view's drop does.
//!
//! Kept in its own file so upstream FilmCraft updates rarely touch it.

use craft::ui::contract::ListDrag;
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::panels::project::ProjectKey;

/// A drag of the Icon view's own cards in progress: what it carries and where the pointer was.
#[derive(Clone, Debug, PartialEq)]
pub struct HeldDrag {
    pub prefix: String,
    pub keys: Vec<ProjectKey>,
    pub at: egui::Pos2,
    /// The drag turned the accessibility tree on (to find the card under the pointer): off again
    /// when it ends.
    pub tree_on: bool,
}

/// Follow this pass's drag of `prefix`'s cards (`drag`, from the bin's events) and, when it ended
/// with the button let go over a bin card, the move that drop means. `dropped`: the bin reported a drop
/// itself this pass (then it is the bin's).
pub fn follow(app: &mut FilmcraftApp, ctx: &egui::Context, prefix: &str, drag: Option<&ListDrag<ProjectKey>>, dropped: bool) -> Option<(String, Value)> {
    let held = &mut app.ui.project_panel.card_drag;
    let host = craft::ui::runtime::windows::WindowHost::of(ctx);
    if let Some(drag) = drag {
        let at = ctx.pointer_latest_pos().or(held.as_ref().map(|h| h.at))?;
        // the cards' keys and bounds are in the accessibility tree, kept only while something reads it
        let tree_on = match held.as_ref() {
            Some(h) => h.tree_on,
            None => {
                let off = host.access_tree_view(ctx.viewport_id()).is_none();
                if off {
                    host.keep_access_tree();
                    ctx.request_repaint();
                }
                off
            }
        };
        *held = Some(HeldDrag { prefix: prefix.to_owned(), keys: drag.keys.clone(), at, tree_on });
        return None;
    }
    if held.as_ref().is_none_or(|h| h.prefix != prefix) {
        return None;
    }
    let ended = held.take()?;
    let tree = host.access_tree_view(ctx.viewport_id());
    if ended.tree_on {
        // an agent's control channel turns it on again for itself each pass
        ctx.disable_accesskit();
    }
    // Escape ends a drag with the button still down: nothing moves
    if dropped || ctx.input(|i| i.pointer.any_down()) {
        return None;
    }
    // the bin card under the pointer, from the window's accessibility tree (the cards' automation keys)
    let card = format!("{prefix}.bin.");
    let tree = tree?;
    let into = tree.keys().into_iter().find_map(|node| {
        let bin: u64 = tree.key_of(node)?.strip_prefix(&card)?.parse().ok()?;
        tree.bounds_of(node).filter(|r| r.contains(ended.at)).map(|_| bin)
    })?;
    // a bin never goes into itself or one inside it
    let project = &app.session.project;
    let inside = |b: u64| {
        let mut at = Some(filmcraft_project::BinId(into));
        while let Some(bin) = at {
            if bin.0 == b {
                return true;
            }
            at = crate::panels::project::parent_bin(&project.root, bin);
        }
        false
    };
    let items: Vec<u64> = ended
        .keys
        .iter()
        .filter_map(|k| match k {
            ProjectKey::Item(id) => (project.root.parent_of(filmcraft_project::ItemId(*id)).map(|b| b.0) != Some(into)).then_some(*id),
            ProjectKey::Bin(id) => {
                (!inside(*id) && crate::panels::project::parent_bin(&project.root, filmcraft_project::BinId(*id)).map(|b| b.0) != Some(into)).then_some(*id)
            }
        })
        .collect();
    (!items.is_empty()).then(|| ("project.moveToBin".to_owned(), json!({"items": items, "bin": into})))
}
