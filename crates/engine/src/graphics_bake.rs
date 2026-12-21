//! Fork feature: bake a group of plain shape layers of a graphic into one Image shape.
//!
//! A designed title can be dozens of small shapes (a pixel-art head is one rectangle per pixel).
//! Each is a layer to evaluate, raster and list, every frame and in every panel. Baking draws the
//! group once, at ten times its size, into a PNG that one Image shape (4) shows over the group's
//! box: the same picture at the size it was drawn, and still sharp when the graphic is scaled up.
//! A pin the group shared (the head following the name it sits beside) carries over to the image.
//!
//! Kept in its own file so upstream FilmCraft updates rarely touch it.

use serde_json::{Value, json};

use filmcraft_geom::{Affine, Vec2};
use filmcraft_project::graphic::{self, LayerSpec, layer_indices};
use filmcraft_project::graphic_design::{Pin, PinTarget};
use filmcraft_project::{EffectInstance, ParamValue};
use filmcraft_render::graphic_clip::{composite_raster, encode_picture, graphic_specs, layer_bounds, layer_matrix, raster_layer, xform};
use filmcraft_time::Tick;

use crate::commands::{CommandSpec, NamedKeys, bad, has_seq};
use crate::{EngineError, Result, Session};

/// How many picture pixels a baked shape layer pixel becomes: the group stays sharp up to ten
/// times its size, and shapes placed on tenths of a pixel (as drawn ones are) land on whole ones.
pub const BAKE_SCALE: f64 = 10.0;

/// The fewest layers worth baking.
pub const MIN_BAKE: usize = 2;

/// Why `layers` (effect indices) of `effects` cannot be baked, if they cannot.
fn refuse(effects: &[EffectInstance], layers: &[usize]) -> Option<String> {
    if layers.len() < MIN_BAKE {
        return Some(format!("pick at least {MIN_BAKE} layers to bake"));
    }
    if layers.windows(2).any(|w| w[1] != w[0] + 1) {
        return Some("the layers to bake must be next to each other in the layer order".into());
    }
    for &i in layers {
        let Some(e) = effects.get(i) else { return Some("no such layer".into()) };
        if e.effect != graphic::SHAPE_LAYER {
            return Some("only shape layers can be baked".into());
        }
        if !e.enabled {
            return Some("a hidden layer cannot be baked".into());
        }
        if e.params.values().any(|p| !p.keyframes.is_empty()) {
            return Some("an animated layer cannot be baked".into());
        }
    }
    None
}

/// The group's pin: the pin every layer of it shares (target and edges), if they share one.
fn shared_pin(effects: &[EffectInstance], layers: &[usize]) -> std::result::Result<Option<Pin>, String> {
    let pins: Vec<Option<&Pin>> = layers.iter().map(|i| effects[*i].layer.as_ref().and_then(|l| l.pin.as_ref())).collect();
    let first = pins[0];
    let same = |a: Option<&Pin>, b: Option<&Pin>| match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.to == b.to && [a.left, a.top, a.right, a.bottom] == [b.left, b.top, b.right, b.bottom],
        _ => false,
    };
    if !pins.iter().all(|p| same(*p, first)) {
        return Err("the layers are pinned differently".into());
    }
    if first.is_some_and(|p| (p.left && p.right) || (p.top && p.bottom)) {
        return Err("a layer pinned on opposite edges stretches, so it cannot be baked".into());
    }
    Ok(first.cloned())
}

/// The picture of `specs` drawn over `bounds` (graphic canvas pixels, whole) with `scale`
/// picture pixels per canvas pixel, as an Image shape holds it.
fn picture(specs: &[&LayerSpec], bounds: [f64; 4], scale: f64) -> std::result::Result<String, String> {
    let (w, h) = (((bounds[2] - bounds[0]) * scale).round().max(1.0) as usize, ((bounds[3] - bounds[1]) * scale).round().max(1.0) as usize);
    if w * h > 8192 * 8192 {
        return Err("the layers cover too much of the frame to bake".into());
    }
    let mut img = filmcraft_render::Image::new(w, h);
    if scale == 1.0 {
        // drawn where the frame draws them (edges that fall on a sample are decided alike), then
        // moved into the picture by whole pixels
        let (cw, ch) = (bounds[2].max(1.0) as usize, bounds[3].max(1.0) as usize);
        for spec in specs {
            if let Some(r) = raster_layer(spec, &xform(&layer_matrix(spec)), cw, ch) {
                composite_raster(&mut img, &r, -(bounds[0] as i32), -(bounds[1] as i32));
            }
        }
    } else {
        let to_picture = Affine::scale(scale, scale).then_apply(&Affine::translate(-bounds[0], -bounds[1]));
        for spec in specs {
            if let Some(r) = raster_layer(spec, &xform(&to_picture.then_apply(&layer_matrix(spec))), w, h) {
                composite_raster(&mut img, &r, 0, 0);
            }
        }
    }
    encode_picture(w, h, &img.px).ok_or_else(|| "the picture could not be encoded".into())
}

/// Bake `layers` (effect indices, next to each other) of a graphic's `effects` into one Image
/// shape named `name`, in their place. `canvas` is the frame the graphic is laid out on. Returns
/// the new layer's effect index.
pub fn bake(effects: &mut Vec<EffectInstance>, layers: &[usize], canvas: (u32, u32), name: &str) -> std::result::Result<usize, String> {
    if let Some(why) = refuse(effects, layers) {
        return Err(why);
    }
    let pin = shared_pin(effects, layers)?;
    // the layers as drawn, pins resolved, by effect index
    let order = layer_indices(effects);
    let specs = graphic_specs(effects, Tick::ZERO, canvas);
    let spec_of = |i: usize| order.iter().position(|j| *j == i).and_then(|k| specs.get(k));
    let group: Vec<&LayerSpec> = layers.iter().filter_map(|i| spec_of(*i)).collect();
    if group.len() != layers.len() {
        return Err("a layer has nothing to draw".into());
    }
    if group.iter().any(|s| !s.appearance.strokes.is_empty() || s.appearance.shadow.is_some() || s.appearance.background.is_some()) {
        return Err("a layer with a stroke, a shadow or a background cannot be baked".into());
    }
    let bounds = group
        .iter()
        .map(|s| layer_bounds(s))
        .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, l| [b[0].min(l[0]), b[1].min(l[1]), b[2].max(l[2]), b[3].max(l[3])]);
    if !(bounds[2] > bounds[0] && bounds[3] > bounds[1]) {
        return Err("the layers have no size".into());
    }
    // on whole canvas pixels, so at 100 % the image is exactly the pixels the layers drew
    let bounds = [bounds[0].floor() - 1.0, bounds[1].floor() - 1.0, bounds[2].ceil() + 1.0, bounds[3].ceil() + 1.0];
    let fine = picture(&group, bounds, BAKE_SCALE)?;
    let exact = picture(&group, bounds, 1.0)?;
    // the image keeps the group's pin, measured from the box it now has
    let pin = match pin {
        Some(p) => {
            let target = match p.to {
                PinTarget::Frame => [0.0, 0.0, f64::from(canvas.0), f64::from(canvas.1)],
                PinTarget::Layer(uid) => specs.iter().find(|s| s.uid == uid).map(layer_bounds).ok_or("the layers are pinned to a missing layer")?,
            };
            Some(Pin::new(p.to, [p.left, p.top, p.right, p.bottom], bounds, target))
        }
        None => None,
    };
    let (w, h) = (bounds[2] - bounds[0], bounds[3] - bounds[1]);
    let mut e = graphic::new_shape_layer(0, Vec2::new(bounds[0] + w / 2.0, bounds[1] + h / 2.0), Vec2::new(w, h), Vec::new());
    let set = |e: &mut EffectInstance, id: &str, v: ParamValue| {
        if let Some(p) = e.params.get_mut(id) {
            p.value = v;
        }
    };
    set(&mut e, "shape", ParamValue::Choice(4));
    set(&mut e, "image", ParamValue::Text(fine));
    set(&mut e, "image_1x", ParamValue::Text(exact));
    set(&mut e, "name", ParamValue::Text(name.to_string()));
    let uid = effects.iter().filter_map(|x| x.layer.as_ref().map(|l| l.uid)).max().unwrap_or(0) + 1;
    let extra = e.layer.get_or_insert_with(Default::default);
    extra.uid = uid;
    extra.pin = pin;
    let at = layers[0];
    effects.drain(at..=layers[layers.len() - 1]);
    effects.insert(at, e);
    Ok(at)
}

/// The group of a head caption to bake, as effect indices: the longest run of shape layers next
/// to each other that are pinned to the same shape layer (a head's pixels, pinned to its frame).
pub fn pixel_group(effects: &[EffectInstance]) -> Option<Vec<usize>> {
    let target_of = |e: &EffectInstance| match e.layer.as_ref().and_then(|l| l.pin.as_ref()).map(|p| p.to) {
        Some(PinTarget::Layer(uid)) if e.effect == graphic::SHAPE_LAYER => Some(uid),
        _ => None,
    };
    let is_shape_uid = |uid: u64| effects.iter().any(|e| e.effect == graphic::SHAPE_LAYER && e.layer.as_ref().is_some_and(|l| l.uid == uid));
    let mut best: Option<Vec<usize>> = None;
    let mut i = 0;
    while i < effects.len() {
        let Some(uid) = target_of(&effects[i]).filter(|u| is_shape_uid(*u)) else {
            i += 1;
            continue;
        };
        let mut j = i;
        while j < effects.len() && target_of(&effects[j]) == Some(uid) {
            j += 1;
        }
        if best.as_ref().is_none_or(|b| j - i > b.len()) {
            best = Some((i..j).collect());
        }
        i = j;
    }
    best.filter(|b| b.len() >= MIN_BAKE * 2).filter(|b| refuse(effects, b).is_none())
}

fn bake_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let clip = crate::graphics::target_clip(s, p).ok_or_else(|| bad("graphics.bakeLayers", "no graphic clip"))?;
    let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let canvas = (seq.settings.width, seq.settings.height);
    let (_, it) = seq.find_item(clip).ok_or_else(|| bad("graphics.bakeLayers", "no such clip"))?;
    let order = layer_indices(&it.effects);
    let layers: Vec<usize> = match p.get("layers").and_then(Value::as_array) {
        Some(list) => list.iter().filter_map(Value::as_u64).filter_map(|l| order.get(l as usize).copied()).collect(),
        None => {
            pixel_group(&it.effects).ok_or_else(|| bad("graphics.bakeLayers", "the graphic has no group of pinned pixel shapes to bake; name the layers"))?
        }
    };
    let name = p.get("name").and_then(Value::as_str).unwrap_or("Image").to_string();
    let baked = layers.len();
    let mut effects = it.effects.clone();
    let at = bake(&mut effects, &layers, canvas, &name).map_err(|e| bad("graphics.bakeLayers", &e))?;
    let layer = layer_indices(&effects).iter().position(|i| *i == at).unwrap_or(0);
    s.edit_sequence("Bake Layers into an Image", |q, _, st| {
        let (_, it) = q.find_item_mut(clip).ok_or(filmcraft_edit::EditError::NoItem(clip))?;
        it.effects = effects;
        st.graphic_layers.clear();
        Ok(())
    })?;
    Ok(json!({"clip": clip.0, "baked": baked, "layer": layer}))
}

fn has_graphic(s: &Session) -> std::result::Result<(), String> {
    has_seq(s)?;
    crate::graphics::target_clip(s, &Value::Null).map(|_| ()).ok_or_else(|| "select a graphic clip".into())
}

pub fn commands() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: "graphics.bakeLayers",
        label: "Bake Layers into an Image",
        menu: &[],
        shortcut: None,
        params: r#"{"clip":id?,"layers":[n]? (graphic layer numbers, next to each other; default: the pixels of a head caption),"name":str?}"#,
        enabled: has_graphic,
        run: bake_cmd,
        journal: true,
        named: NamedKeys::NONE,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_project::graphic::new_text_layer;
    use filmcraft_project::graphic_design::LayerExtra;

    fn set_param(e: &mut EffectInstance, id: &str, v: ParamValue) {
        e.params.get_mut(id).expect(id).value = v;
    }

    fn pin_to(e: &mut EffectInstance, uid: u64, own_uid: u64, offset: f64) {
        e.layer = Some(Box::new(LayerExtra {
            uid: own_uid,
            pin: Some(Pin { to: PinTarget::Layer(uid), left: true, top: false, right: false, bottom: false, offsets: [offset, 0.0, 0.0, 0.0] }),
            ..Default::default()
        }));
    }

    /// A head caption as drawn: a frame pinned to the name, pixels pinned to the frame.
    fn head() -> Vec<EffectInstance> {
        let mut v = Vec::new();
        let mut frame = graphic::new_shape_layer(0, Vec2::new(948.0, 540.0), Vec2::new(88.0, 88.0), Vec::new());
        set_param(&mut frame, "fill_color", ParamValue::Color([1.0, 0.73, 0.0, 1.0]));
        pin_to(&mut frame, 2, 1, -120.0);
        v.push(frame);
        let colours = [[0.89, 0.83, 0.5, 1.0], [0.25, 0.22, 0.22, 1.0], [0.99, 0.68, 0.68, 1.0], [0.18, 0.22, 0.25, 1.0]];
        for (k, (x, y, w)) in [(921.0, 508.5, 18.6), (934.5, 517.5, 9.6), (943.5, 526.5, 9.6), (961.5, 562.5, 27.6), (952.5, 571.5, 9.6), (979.5, 544.5, 9.6)]
            .into_iter()
            .enumerate()
        {
            let mut px = graphic::new_shape_layer(0, Vec2::new(x, y), Vec2::new(w, 9.6), Vec::new());
            set_param(&mut px, "fill_color", ParamValue::Color(colours[k % colours.len()]));
            pin_to(&mut px, 1, 10 + k as u64, x - w / 2.0 - 904.0);
            v.push(px);
        }
        let mut name = new_text_layer("Name", Vec2::new(1016.0, 558.0), 59.5);
        name.layer = Some(Box::new(LayerExtra { uid: 2, ..Default::default() }));
        v.push(name);
        v
    }

    fn draw(effects: &[EffectInstance], m: &Affine) -> filmcraft_render::Image {
        let mut img = filmcraft_render::Image::new(1920, 1080);
        filmcraft_render::graphic_clip::render_graphic_layers(effects, Tick::ZERO, (1920, 1080), m, &mut img);
        img
    }

    /// The baked head draws as its pixels did, at the size it was made, smaller and larger, and
    /// keeps following the name it is pinned beside.
    #[test]
    fn a_baked_head_draws_as_its_pixels_did() {
        let before = head();
        let mut after = before.clone();
        let group = pixel_group(&after).expect("the pixels");
        assert_eq!(group.len(), 6, "the pixels, not the frame or the name");
        bake(&mut after, &group, (1920, 1080), "Head").expect("baked");
        assert_eq!(layer_indices(&after).len(), 3, "the frame, the picture and the name");
        // pixels that differ by more than a trace, and the worst difference
        let compare = |x: &[EffectInstance], y: &[EffectInstance], m: &Affine| {
            let (a, b) = (draw(x, m), draw(y, m));
            let diffs: Vec<f32> = a.px.chunks(4).zip(b.px.chunks(4)).map(|(p, q)| p.iter().zip(q).map(|(u, v)| (u - v).abs()).fold(0.0, f32::max)).collect();
            (diffs.iter().filter(|d| **d > 0.02).count(), diffs.iter().copied().fold(0.0, f32::max))
        };
        // at the size it was made, on whole pixels: exactly its pixels
        let (_, worst) = compare(&before, &after, &Affine::IDENTITY);
        assert!(worst < 1e-3, "the same pixels at 100 %: differs by {worst}");
        // scaled: the same, but where two pixels' antialiased edges met in one screen pixel the
        // frame used to show through a little (a handful of screen pixels)
        for m in [Affine::scale(0.5, 0.5), Affine::translate(-900.0, -400.0).then_apply(&Affine::scale(2.3, 2.3))] {
            let (off, _) = compare(&before, &after, &m);
            assert!(off < 20, "the same picture at {m:?}: {off} pixels differ");
        }
        // the name moves: the head moves with it, by whole pixels exactly, by part of one with at
        // most one fill sample row of an edge decided the other way
        let moved = |v: &[EffectInstance], dx: f64| {
            let mut v = v.to_vec();
            let i = v.iter().position(|e| e.effect == graphic::TEXT_LAYER).unwrap();
            set_param(&mut v[i], "position", ParamValue::Vec2(Vec2::new(1016.0 + dx, 558.0)));
            v
        };
        let (_, worst) = compare(&moved(&before, 200.0), &moved(&after, 200.0), &Affine::IDENTITY);
        assert!(worst < 1e-3, "the head follows the name: differs by {worst}");
        let (_, worst) = compare(&moved(&before, 200.37), &moved(&after, 200.37), &Affine::IDENTITY);
        assert!(worst < 1.0 / filmcraft_text::raster::SUB as f32, "the head follows the name by part of a pixel: differs by {worst}");
    }

    #[test]
    fn animated_or_scattered_layers_are_not_baked() {
        let mut v = head();
        assert!(bake(&mut v.clone(), &[1, 3], (1920, 1080), "x").is_err(), "not next to each other");
        let k = filmcraft_project::Keyframe::new(Tick(1), ParamValue::Vec2(Vec2::new(0.0, 0.0)));
        v[2].params.get_mut("position").unwrap().keyframes.push(k);
        assert!(bake(&mut v, &[1, 2, 3], (1920, 1080), "x").is_err(), "an animated layer");
    }
}
