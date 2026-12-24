//! Fork: keyframes on characters of a text layer.
//!
//! A layer's parameters (Font Size, Fill Color…) animate the whole layer. Here the same properties
//! animate for a range of characters: one word turns red and grows while the rest of the line
//! stays, the letters beside it making room as it grows.
//!
//! The keyframes live in the characters' own style ([`CharStyle::keys`], by the id of the layer
//! parameter they override), so everything that carries character styles carries them: splitting
//! and joining runs, typing in the text ([`adjust_runs`](crate::graphic_design::adjust_runs)),
//! copying and cutting clips, saving. Their times are media times, like the layer's own
//! keyframes. [`runs_at`] turns them into plain styles at one time, which is all the renderer sees.
//!
//! A property is either a plain override or has keyframes, never both: setting a plain value on
//! characters that have keyframes there sets a keyframe ([`apply_char_style_at`]), and a property
//! whose last keyframe goes is a plain override again.

use std::borrow::Cow;

use filmcraft_time::Tick;

use crate::effect::{EffectInstance, find_effect};
use crate::graphic_design::{CharStyle, LayerExtra, StyleRun, compress, expand};
use crate::keyframe::{Interpolation, Keyframe, Param, ParamValue};

/// The character properties that can have keyframes, by the id of the layer parameter they override.
pub const ANIMATABLE: [&str; 8] = ["size", "fill_color", "stroke_color", "stroke_width", "stroke2_color", "stroke2_width", "tracking", "baseline_shift"];

impl CharStyle {
    /// The plain override of the animatable property `id` (`None`: inherited, or it has keyframes).
    pub fn value(&self, id: &str) -> Option<ParamValue> {
        let num = |v: Option<f32>| v.map(|v| ParamValue::Float(f64::from(v)));
        match id {
            "size" => num(self.size),
            "stroke_width" => num(self.stroke_width),
            "stroke2_width" => num(self.stroke2_width),
            "tracking" => num(self.tracking),
            "baseline_shift" => num(self.baseline_shift),
            "fill_color" => self.fill.map(ParamValue::Color),
            "stroke_color" => self.stroke_color.map(ParamValue::Color),
            "stroke2_color" => self.stroke2_color.map(ParamValue::Color),
            _ => None,
        }
    }

    fn set_value(&mut self, id: &str, v: Option<&ParamValue>) {
        let num = v.and_then(ParamValue::as_f64).map(|v| v as f32);
        let color = v.and_then(ParamValue::as_color);
        match id {
            "size" => self.size = num,
            "stroke_width" => self.stroke_width = num,
            "stroke2_width" => self.stroke2_width = num,
            "tracking" => self.tracking = num,
            "baseline_shift" => self.baseline_shift = num,
            "fill_color" => self.fill = color,
            "stroke_color" => self.stroke_color = color,
            "stroke2_color" => self.stroke2_color = color,
            _ => {}
        }
    }

    /// The style at media time `t`: every property with keyframes as a plain override.
    pub fn at(&self, t: Tick) -> CharStyle {
        let mut s = self.clone();
        for (id, p) in std::mem::take(&mut s.keys) {
            s.set_value(&id, Some(&p.value_at(t)));
        }
        s
    }
}

/// The keyframes of `base` with `over` laid over it (the rest of [`CharStyle::merged`]): keyframes
/// replace a plain value under them, and a plain value replaces keyframes under it.
pub(crate) fn merge_keys(base: &CharStyle, over: &CharStyle, out: &mut CharStyle) {
    if base.keys.is_empty() && over.keys.is_empty() {
        return;
    }
    out.keys = base.keys.clone();
    out.keys.retain(|id, _| over.value(id).is_none());
    for (id, p) in &over.keys {
        out.set_value(id, None);
        out.keys.insert(id.clone(), p.clone());
    }
}

/// `runs` at media time `t`, with keyframes turned into plain values.
pub fn runs_at(runs: &[StyleRun], t: Tick) -> Cow<'_, [StyleRun]> {
    if runs.iter().all(|r| r.style.keys.is_empty()) {
        return Cow::Borrowed(runs);
    }
    Cow::Owned(runs.iter().map(|r| StyleRun { start: r.start, end: r.end, style: r.style.at(t) }).collect())
}

/// The character styles of a layer.
pub fn runs_of(e: &EffectInstance) -> &[StyleRun] {
    e.layer.as_ref().map_or(&[], |x| &x.runs)
}

/// Replace the character styles of a layer.
pub fn set_runs(e: &mut EffectInstance, runs: Vec<StyleRun>) {
    let x: &mut LayerExtra = e.layer.get_or_insert_with(Default::default);
    x.runs = runs;
    if x.is_empty() {
        e.layer = None;
    }
}

/// Every parameter with keyframes on the characters of a layer (`EffectInstance::layer`), to
/// change their times.
pub fn key_params_mut(layer: &mut Option<Box<LayerExtra>>) -> impl Iterator<Item = &mut Param> {
    layer.iter_mut().flat_map(|x| x.runs.iter_mut()).flat_map(|r| r.style.keys.values_mut())
}

/// Turns character properties left without keyframes (by an edit through [`key_params_mut`]) into
/// plain overrides.
pub fn settle(layer: &mut Option<Box<LayerExtra>>) {
    for r in layer.iter_mut().flat_map(|x| x.runs.iter_mut()) {
        let still: Vec<(String, ParamValue)> = r.style.keys.iter().filter(|(_, p)| !p.is_animated()).map(|(id, p)| (id.clone(), p.value.clone())).collect();
        for (id, v) in still {
            r.style.keys.remove(&id);
            r.style.set_value(&id, Some(&v));
        }
    }
}

/// Whether some character of the layer has keyframes.
pub fn is_animated(e: &EffectInstance) -> bool {
    runs_of(e).iter().any(|r| !r.style.keys.is_empty())
}

/// [`Param::set_at`], with a keyframe set before all others easing as the next one does: a smooth
/// move stays smooth whichever end is set first.
pub fn set_key(p: &mut Param, t: Tick, v: ParamValue) {
    let first = p.keyframes.first().map(|k| (k.time, k.interp));
    p.set_at(t, v);
    if let Some((at, interp)) = first
        && t < at
        && let Some(k) = p.keyframes.first_mut()
    {
        k.interp = interp;
    }
}

/// Merge `style` into characters `a..b` of a text of `n` characters at media time `t`: a property
/// that has keyframes on a character gets a keyframe at `t` there, any other a plain value.
pub fn apply_char_style_at(runs: &[StyleRun], n: usize, a: usize, b: usize, style: &CharStyle, t: Tick) -> Vec<StyleRun> {
    let mut chars = expand(runs, n);
    for c in chars.iter_mut().take(b.min(n)).skip(a.min(n)) {
        let mut plain = style.clone();
        for (id, p) in &mut c.keys {
            if let Some(v) = style.value(id) {
                set_key(p, t, v);
                plain.set_value(id, None);
            }
        }
        *c = c.merged(&plain);
    }
    compress(&chars)
}

/// The style of each character of the layer at `t`, and of the characters past them that a longer
/// text at another time has styles for.
fn chars_of(e: &EffectInstance, t: Tick) -> Vec<CharStyle> {
    let runs = runs_of(e);
    let styled = runs.iter().map(|r| r.end).max().unwrap_or(0);
    expand(runs, crate::graphic::text_chars(e, t).max(styled))
}

/// The layer's own parameter `id` (its default where the layer was saved without it).
fn layer_param(e: &EffectInstance, id: &str) -> Option<Param> {
    e.params.get(id).cloned().or_else(|| find_effect(&e.effect)?.param(id).map(|d| Param::new(d.default.clone())))
}

/// `value` kept as the plain override of `id`, unless it is what the layer shows anyway: a
/// property switched on and off again leaves the characters as they were.
fn keep(c: &mut CharStyle, id: &str, value: &ParamValue, layer: Option<&Param>) {
    c.keys.remove(id);
    let same = layer.is_some_and(|p| !p.is_animated() && p.value == *value);
    c.set_value(id, (!same).then_some(value));
}

/// Switch keyframes of `ids` on characters `range` on (a keyframe at media time `t` holding what
/// they show; characters that have keyframes already keep them) or off (what they show at `t`
/// stays). Returns the layer's new character styles.
pub fn animate(e: &EffectInstance, range: (usize, usize), ids: &[&str], on: bool, t: Tick, interp: Interpolation) -> Vec<StyleRun> {
    let mut chars = chars_of(e, t);
    for id in ids.iter().filter(|id| ANIMATABLE.contains(id)) {
        let layer = layer_param(e, id);
        for c in chars.iter_mut().take(range.1).skip(range.0) {
            match (on, c.keys.get(*id)) {
                (true, None) => {
                    let Some(v) = c.value(id).or_else(|| layer.as_ref().map(|p| p.value_at(t))) else { continue };
                    let key = Keyframe { interp, ..Keyframe::new(t, v.clone()) };
                    c.set_value(id, None);
                    c.keys.insert((*id).to_string(), Param { value: v, keyframes: vec![key] });
                }
                (false, Some(p)) => {
                    let v = p.value_at(t);
                    keep(c, id, &v, layer.as_ref());
                }
                _ => {}
            }
        }
    }
    compress(&chars)
}

/// Run `f` on every property among `ids` that has keyframes on characters `range`. A property it
/// leaves without keyframes is a plain override again. Returns the layer's new character styles.
pub fn edit_keys(e: &EffectInstance, range: (usize, usize), ids: &[&str], t: Tick, mut f: impl FnMut(&str, &mut Param)) -> Vec<StyleRun> {
    let mut chars = chars_of(e, t);
    for id in ids {
        let layer = layer_param(e, id);
        for c in chars.iter_mut().take(range.1).skip(range.0) {
            let Some(p) = c.keys.get_mut(*id) else { continue };
            f(id, p);
            if !p.is_animated() {
                let v = p.value.clone();
                keep(c, id, &v, layer.as_ref());
            }
        }
    }
    compress(&chars)
}

/// The keyframes of `id` on characters `a..b`: one parameter per distinct animation, in text order.
pub fn params_in<'a>(runs: &'a [StyleRun], (a, b): (usize, usize), id: &str) -> Vec<&'a Param> {
    let mut out: Vec<&Param> = Vec::new();
    for p in runs.iter().filter(|r| r.start < b && a < r.end).filter_map(|r| r.style.keys.get(id)) {
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

#[cfg(test)]
#[path = "char_keys_tests.rs"]
mod tests;
