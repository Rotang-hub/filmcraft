//! Fork effects' pixels (definitions in `filmcraft_project::effect`'s fork file).
//!
//! **Corner Zoom** cuts a corner of the picture (Crop Width and Crop Height: those
//! shares of the frame's sides) and shows it magnified (Zoom) in a window at the same corner, over the rest of the
//! picture, which stays as it was. On an adjustment layer it magnifies the corner of everything
//! under it. The window's inner edges are antialiased and can carry a border.

use rayon::prelude::*;

use filmcraft_project::EffectInstance;

use crate::effects::{FxCtx, choice, color, f};
use crate::image::Image;

/// Corner Zoom (see the module docs).
pub fn corner_zoom(img: &mut Image, e: &EffectInstance, cx: &FxCtx) {
    let (w, h) = (img.w as f32, img.h as f32);
    let crop = (f(e, "crop", cx) / 100.0).clamp(0.0, 1.0);
    // clips made before Crop Height existed: one share for both sides
    let crop_h = if e.param("crop_height").is_some() { (f(e, "crop_height", cx) / 100.0).clamp(0.0, 1.0) } else { crop };
    let zoom = (f(e, "zoom", cx) / 100.0).max(0.01);
    if crop <= 0.0 || crop_h <= 0.0 || (zoom - 1.0).abs() < 1e-4 && f(e, "border", cx) <= 0.0 {
        return;
    }
    let (right, bottom) = match choice(e, "corner") {
        1 => (false, false),
        2 => (true, true),
        3 => (false, true),
        _ => (true, false),
    };
    // the window, in pixels from its corner of the frame
    let (iw, ih) = ((w * crop * zoom).min(w), (h * crop_h * zoom).min(h));
    let bw = (f(e, "border", cx) * cx.px_scale).max(0.0);
    let border = color(e, "border_color", cx);
    let border = [border[0] * border[3], border[1] * border[3], border[2] * border[3], border[3]];
    let src = img.clone();
    let wi = img.w;
    // distance of a pixel span [a, a+1) from the frame's corner edge, mirrored so the corner is 0
    let flip = |v: f32, size: f32, far: bool| if far { size - v } else { v };
    img.px.par_chunks_mut(wi * 4).enumerate().for_each(|(y, row)| {
        let (y0, y1) = (y as f32, y as f32 + 1.0);
        // the row's span measured from the corner edge
        let (dy0, dy1) = if bottom { (h - y1, h - y0) } else { (y0, y1) };
        let cov_y = (ih.min(dy1) - dy0.max(0.0)).clamp(0.0, 1.0);
        if cov_y <= 0.0 {
            return;
        }
        let in_border_y = bw > 0.0 && dy1 > ih - bw;
        for x in 0..wi {
            let (x0, x1) = (x as f32, x as f32 + 1.0);
            let (dx0, dx1) = if right { (w - x1, w - x0) } else { (x0, x1) };
            let cov_x = (iw.min(dx1) - dx0.max(0.0)).clamp(0.0, 1.0);
            if cov_x <= 0.0 {
                continue;
            }
            // what the window shows here: the corner's pixel `zoom` times nearer the corner
            let (dx, dy) = ((dx0 + dx1) * 0.5 / zoom, (dy0 + dy1) * 0.5 / zoom);
            let mut s = src.sample_bilinear_clamped(flip(dx, w, right), flip(dy, h, bottom));
            // the border along the window's inner edges
            if in_border_y || (bw > 0.0 && dx1 > iw - bw) {
                let inner = |d0: f32, d1: f32, size: f32| ((d1.min(size) - (size - bw).max(d0)).max(0.0) / (d1 - d0)).clamp(0.0, 1.0);
                let k = inner(dx0, dx1, iw).max(inner(dy0, dy1, ih));
                for i in 0..4 {
                    s[i] = s[i] * (1.0 - k) + border[i] * k;
                }
            }
            let cov = cov_x * cov_y;
            let p = &mut row[x * 4..x * 4 + 4];
            for i in 0..4 {
                p[i] = p[i] * (1.0 - cov) + s[i] * cov;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_project::ParamValue;
    use filmcraft_project::effect::find_effect;

    fn cx() -> FxCtx<'static> {
        FxCtx {
            t: filmcraft_time::Tick::ZERO,
            px_scale: 1.0,
            mask_scale: 1.0,
            seconds: 0.0,
            timecode: "",
            clip_name: "",
            project: None,
            env: None,
            frame_rate: 30.0,
            working: Default::default(),
        }
    }

    /// A 100×60 frame: a red square in the top-right 10×10, grey elsewhere.
    fn frame() -> Image {
        let mut img = Image::filled(100, 60, [0.2, 0.2, 0.2, 1.0]);
        for y in 0..10 {
            for x in 90..100 {
                img.px[(y * 100 + x) * 4..][..4].copy_from_slice(&[1.0, 0.0, 0.0, 1.0]);
            }
        }
        img
    }

    fn zoom(crop: f64, zoom: f64) -> EffectInstance {
        let mut e = find_effect("corner_zoom").unwrap().instance();
        set(&mut e, "crop", ParamValue::Float(crop));
        set(&mut e, "crop_height", ParamValue::Float(crop));
        set(&mut e, "zoom", ParamValue::Float(zoom));
        e
    }

    fn set(e: &mut EffectInstance, id: &str, v: ParamValue) {
        e.param_mut(id).unwrap().value = v;
    }

    fn red(img: &Image, x: usize, y: usize) -> bool {
        let p = img.get(x, y);
        p[0] > 0.9 && p[1] < 0.1
    }

    #[test]
    fn the_top_right_corner_is_shown_bigger_over_the_rest() {
        let mut img = frame();
        // the top-right 20 % (20×12) shown at 300 % (60×36)
        corner_zoom(&mut img, &zoom(20.0, 300.0), &cx());
        assert!(red(&img, 99, 0) && red(&img, 75, 25), "the red corner, three times as big");
        assert!(!red(&img, 65, 25) && !red(&img, 75, 32), "but no bigger");
        assert_eq!(img.get(10, 50), frame().get(10, 50), "outside the window the picture is as it was");
        assert_eq!(img.get(30, 20), frame().get(30, 20));
    }

    #[test]
    fn more_crop_or_zoom_makes_the_window_bigger() {
        // where the window's red border starts along the top row (further left: a wider window)
        let left_edge = |crop: f64, z: f64| {
            let mut e = zoom(crop, z);
            set(&mut e, "border", ParamValue::Float(2.0));
            set(&mut e, "border_color", ParamValue::Color([1.0, 0.0, 0.0, 1.0]));
            let mut img = Image::filled(100, 60, [0.0, 0.0, 1.0, 1.0]);
            corner_zoom(&mut img, &e, &cx());
            (0..100).find(|x| red(&img, *x, 0)).unwrap()
        };
        let small = left_edge(20.0, 200.0);
        assert!(left_edge(30.0, 200.0) < small, "more crop: a wider window");
        assert!(left_edge(20.0, 300.0) < small, "more zoom: a wider window");
    }

    #[test]
    fn width_and_height_are_cut_separately() {
        // the window's size, read off its red border along the top row and the right column
        let window = |e: &EffectInstance| {
            let mut e = e.clone();
            set(&mut e, "border", ParamValue::Float(2.0));
            set(&mut e, "border_color", ParamValue::Color([1.0, 0.0, 0.0, 1.0]));
            let mut img = Image::filled(100, 60, [0.0, 0.0, 1.0, 1.0]);
            corner_zoom(&mut img, &e, &cx());
            (100 - (0..100).find(|x| red(&img, *x, 0)).unwrap(), (0..60).rfind(|y| red(&img, 99, *y)).unwrap() + 1)
        };
        let both = zoom(20.0, 200.0);
        let (w, h) = window(&both);
        let mut tall = both.clone();
        set(&mut tall, "crop_height", ParamValue::Float(40.0));
        let (tw, th) = window(&tall);
        assert!(tw == w && th > h, "only the height grows: {w}x{h} to {tw}x{th}");
        // a clip from before the height had its own value keeps its shape
        let mut old = both.clone();
        old.params.remove("crop_height");
        set(&mut old, "crop", ParamValue::Float(40.0));
        assert_eq!(window(&old), window(&zoom(40.0, 200.0)));
    }
}
