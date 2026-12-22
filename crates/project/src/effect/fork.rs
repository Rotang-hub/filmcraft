//! Fork effects (not in upstream FilmCraft), kept in their own file so upstream updates rarely
//! touch them. Pixel implementations live in `filmcraft_render::fork_fx`.

use super::{DISTORT, EffectDef, ch, col, f, fs, video};

/// Ids of our own effects (not in Premiere's catalogue).
pub const IDS: &[&str] = &["corner_zoom"];

/// The corners Corner Zoom can magnify.
pub const CORNERS: &[&str] = &["Top Right", "Top Left", "Bottom Right", "Bottom Left"];

pub(super) fn defs() -> Vec<EffectDef> {
    let mut zoom = video(
        "corner_zoom",
        "Corner Zoom",
        DISTORT,
        vec![
            ch("corner", "Corner", CORNERS, 0),
            // `crop` was both sides' share before the height had its own: a clip without
            // `crop_height` still uses it for both
            f("crop", "Crop Width", 30.0, 1.0, 100.0, "%"),
            f("crop_height", "Crop Height", 30.0, 1.0, 100.0, "%"),
            fs("zoom", "Zoom", 200.0, (100.0, 1000.0), (100.0, 400.0), "%", 1),
            fs("border", "Border Width", 0.0, (0.0, 200.0), (0.0, 20.0), "", 1),
            col("border_color", "Border Color", [1.0, 1.0, 1.0, 1.0]),
        ],
    );
    // CPU only
    zoom.accelerated = false;
    vec![zoom]
}
