//! Center Guides: the monitor transport button draws lines through the middle of the picture
//! while it is on, and the second click takes them away again.

use crate::support::{Drive, Launch, builder, demo_session, driver};

driver!(Driver);

/// Pixels of the accent colour on the picture's centre column, as a share of its height.
fn accent_on_centre_column(d: &mut Driver) -> Option<f64> {
    let [x, y, w, h] = d.element("program.picture").expect("program picture");
    let accent = d.app().tokens.accent;
    d.frames(2);
    let img = match d.parts().0.render() {
        Ok(img) => img,
        Err(e) => {
            eprintln!("rendering is not available here, skipped: {e}");
            return None;
        }
    };
    let ppp = img.width() as f32 / d.parts().0.ctx.content_rect().width();
    let cx = ((x + w / 2.0) * ppp) as u32;
    let (top, bottom) = ((y * ppp) as u32, ((y + h) * ppp) as u32);
    let near = |p: &image::Rgba<u8>| p.0[..3].iter().zip([accent.r(), accent.g(), accent.b()]).all(|(a, b)| a.abs_diff(b) <= 24);
    let hits = (top..bottom).filter(|&yy| (cx.saturating_sub(1)..=cx + 1).any(|xx| near(img.get_pixel(xx, yy)))).count();
    Some(hits as f64 / (bottom - top).max(1) as f64)
}

#[test]
fn the_center_guides_button_draws_and_removes_lines_through_the_middle() {
    let mut d = Driver::open(demo_session(), builder());
    d.frames(4);
    let before = accent_on_centre_column(&mut d);
    d.click("program.transport.view.centerGuides");
    assert!(d.app().ui.program.center_guides, "the button turns the guides on");
    let on = accent_on_centre_column(&mut d);
    d.click("program.transport.view.centerGuides");
    assert!(!d.app().ui.program.center_guides, "a second click turns them off");
    let off = accent_on_centre_column(&mut d);
    if let (Some(before), Some(on), Some(off)) = (before, on, off) {
        assert!(on > 0.9, "the vertical guide runs the full height of the picture ({on})");
        assert!(on > before + 0.5 && on > off + 0.5, "the line comes and goes with the button ({before} → {on} → {off})");
    }
}
