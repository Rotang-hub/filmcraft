use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::Session;

#[test]
fn the_render_bar_is_worked_out_in_the_background_and_shown_when_ready() {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    let seq = s.state.active_sequence.unwrap();
    let store = Arc::clone(&s.previews);
    let project = Arc::new(s.project.clone());
    // not known yet: an answer at once (nothing to show), worked out meanwhile
    let (first, ready) = store.bar_nowait(&project, seq);
    assert!(!ready && first.is_empty());
    let deadline = Instant::now() + Duration::from_secs(20);
    let bar = loop {
        let (bar, ready) = store.bar_nowait(&project, seq);
        if ready {
            break bar;
        }
        assert!(Instant::now() < deadline, "the bar was never worked out");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(bar, store.bar(&project, seq), "the same bar as worked out directly");
    // a newer snapshot shows the older bar until its own is ready
    let newer = Arc::new(s.project.clone());
    let (stale, _) = store.bar_nowait(&newer, seq);
    assert_eq!(stale, bar);
}
