//! Fork fix: clips with a custom label colour show it on the timeline.
//!
//! The Timeline widget paints a clip from a 16-slot label palette, one slot per preset label, so
//! a custom colour (`edit.label` with `#RRGGBB`) was saved but drawn as the clip's preset label.
//! The presets no clip, track or default label of the sequence uses lend their slots to the
//! custom colours its clips use; past 16 colours, a custom one falls back to its preset label.
//!
//! Kept in its own file so upstream FilmCraft updates rarely touch it.

use std::cell::RefCell;

use craft::timeline::MarkerColor;
use craft::timeline::ui::LabelPalette;
use filmcraft_project::{HexColor, ItemId, Label, Sequence, TrackItem};

use crate::FilmcraftApp;
use crate::panels::labels::marker_color;

/// Which palette slot each custom colour of a sequence takes.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Slots(Vec<(HexColor, u8)>);

impl Slots {
    /// The slots of `seq`'s custom clip colours, given the preset labels it uses.
    pub(super) fn of(app: &FilmcraftApp, seq: &Sequence) -> Self {
        let d = &app.session.prefs.labels.defaults;
        let mut used = [false; 16];
        let mut mark = |l: Label| used[usize::from(marker_color(l).0) % 16] = true;
        for l in [d.movie, d.video, d.audio, d.still] {
            mark(l);
        }
        let mut customs: Vec<HexColor> = Vec::new();
        for tr in seq.all_tracks() {
            if let Some(l) = tr.label {
                mark(l);
            }
            for it in &tr.items {
                match it.custom_label_color {
                    Some(c) if !customs.contains(&c) => customs.push(c),
                    Some(_) => {}
                    None => mark(it.label),
                }
            }
        }
        let free = (0u8..16).filter(|i| !used[usize::from(*i)]);
        Self(customs.into_iter().zip(free).collect())
    }

    /// The slot `it` is painted from.
    pub(super) fn label(&self, it: &TrackItem) -> MarkerColor {
        it.custom_label_color.and_then(|c| self.0.iter().find(|(h, _)| *h == c)).map_or_else(|| marker_color(it.label), |(_, slot)| MarkerColor(*slot))
    }

    /// `base` with the custom colours in their slots.
    pub(super) fn palette(&self, mut base: LabelPalette) -> LabelPalette {
        for (c, slot) in &self.0 {
            let [r, g, b] = c.0;
            base.0[usize::from(*slot) % 16] = egui::Color32::from_rgb(r, g, b);
        }
        base
    }
}

thread_local! {
    /// The slots of the last sequence and revision asked for: the palette is asked for per frame
    /// and per clip badge, and the slots change only with an edit.
    static CACHE: RefCell<Option<((ItemId, u64), Slots)>> = const { RefCell::new(None) };
}

/// The slots of the active sequence, worked out once per project revision.
pub(super) fn slots(app: &FilmcraftApp) -> Slots {
    let Some((id, seq)) = app.session.state.active_sequence.and_then(|id| app.session.project.sequence(id).map(|s| (id, s))) else {
        return Slots::default();
    };
    let key = (id, app.session.revision);
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if let Some((k, s)) = c.as_ref()
            && *k == key
        {
            return s.clone();
        }
        let s = Slots::of(app, seq);
        *c = Some((key, s.clone()));
        s
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_custom_colour_takes_a_slot_no_preset_in_use_has() {
        let mut session = filmcraft_engine::Session::default();
        session.execute("file.openDemoProject", serde_json::json!({})).expect("the demo");
        let mut app = FilmcraftApp::new(session, &egui::Context::default());
        let seq_id = app.session.state.active_sequence.expect("a sequence");
        let custom = HexColor::parse("#555C57").expect("hex");
        let clip = app.session.project.sequence(seq_id).unwrap().video_tracks[0].items[0].id;
        app.session.execute("edit.label", serde_json::json!({"label": custom.hex(), "clips": [clip.0]})).expect("labelled");
        let seq = app.session.project.sequence(seq_id).unwrap();
        let it = seq.find_item(clip).and_then(|(t, _)| seq.track(t)).and_then(|t| t.item(clip)).expect("the clip").clone();
        let slots = slots(&app);
        let slot = slots.label(&it);
        assert_ne!(slot, marker_color(it.label), "drawn from a slot of its own, not its preset label's");
        let presets: Vec<MarkerColor> =
            seq.all_tracks().flat_map(|t| &t.items).filter(|i| i.custom_label_color.is_none()).map(|i| marker_color(i.label)).collect();
        assert!(!presets.contains(&slot), "no preset clip shares that slot");
        let painted = slots.palette(LabelPalette::default()).0[usize::from(slot.0)];
        assert_eq!(painted, egui::Color32::from_rgb(0x55, 0x5C, 0x57), "the slot paints the custom colour");
    }
}
