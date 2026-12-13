//! Fork: the Music Suggestions panel (Window ▸ Music Suggestions).
//!
//! **Music folders**: the user's own song folders (`bgm.folders`); **Measure Songs** measures new
//! and changed files on a worker thread (`filmcraft_engine::bgm`). **Learn from This Project**
//! learns which music the user placed under which scenes in the open project's sequences.
//! **Suggest** measures the scene of In to Out (else the selected clips, else 30 s from the
//! playhead) and lists the songs that fit it best; each row can be heard in the Source monitor or
//! placed on the music track over that range (`bgm.place`).
//!
//! Automation ids: `bgm.addFolder`, `bgm.folder.remove.<n>`, `bgm.scan`, `bgm.learn`, `bgm.forget`,
//! `bgm.suggest`, `bgm.cancel`, `bgm.pick.<n>.preview`, `bgm.pick.<n>.place`.
//!
//! Kept in its own file so upstream FilmCraft updates rarely touch it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use egui::{Rect, RichText, vec2};
use filmcraft_engine::bgm::{self, Pick, Sample, Scene, Song};
use filmcraft_time::Tick;
use serde_json::json;

use crate::FilmcraftApp;
use crate::native_dialogs::FileDialog;

const PICKS: usize = 12;

enum Outcome {
    Scanned { keep: Vec<Song>, measured: Vec<Song>, failed: usize, removed: usize },
    Learned(Vec<Sample>),
    Scene(Scene),
}

#[derive(Default)]
struct Job {
    label: String,
    progress: f32,
    cancel: AtomicBool,
    done: Option<Result<Outcome, String>>,
}

#[derive(Clone, Default)]
struct State {
    job: Option<Arc<Mutex<Job>>>,
    /// The range being (or last) suggested for.
    range: Option<(Tick, Tick)>,
    picks: Vec<Pick>,
}

fn state_id() -> egui::Id {
    egui::Id::unique("filmcraft-bgm")
}

fn lock(job: &Arc<Mutex<Job>>) -> std::sync::MutexGuard<'_, Job> {
    job.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Run `work` on a worker thread with a progress callback; the panel picks up its result.
fn spawn(label: &str, work: impl FnOnce(&mut dyn FnMut(usize, usize) -> bool) -> Result<Outcome, String> + Send + 'static) -> Result<Arc<Mutex<Job>>, String> {
    let job = Arc::new(Mutex::new(Job { label: label.to_string(), ..Job::default() }));
    let j = job.clone();
    std::thread::Builder::new()
        .name("bgm".into())
        .spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                work(&mut |done, total| {
                    let mut g = lock(&j);
                    g.progress = done as f32 / total.max(1) as f32;
                    !g.cancel.load(Ordering::Relaxed)
                })
            }))
            .unwrap_or_else(|_| Err("the music worker stopped unexpectedly".into()));
            lock(&j).done = Some(r);
        })
        .map_err(|e| e.to_string())?;
    Ok(job)
}

fn start_scan(app: &mut FilmcraftApp) -> Result<Arc<Mutex<Job>>, String> {
    let lib = bgm::library(&mut app.session);
    if lib.folders.is_empty() {
        return Err(tl!("Add a music folder first").into());
    }
    let plan = bgm::scan_plan(lib);
    let (media, services) = bgm::opener(&app.session);
    spawn(tl!("Measuring the songs…"), move |progress| {
        let mut measured = Vec::new();
        let mut failed = 0;
        for (i, f) in plan.measure.iter().enumerate() {
            if !progress(i, plan.measure.len()) {
                return Err(tl!("Cancelled").into());
            }
            match bgm::measure_file(&media, &*services, f) {
                Some(s) => measured.push(s),
                None => failed += 1,
            }
        }
        Ok(Outcome::Scanned { keep: plan.keep, measured, failed, removed: plan.removed })
    })
}

fn start_learn(app: &mut FilmcraftApp) -> Result<Arc<Mutex<Job>>, String> {
    let plans = bgm::learn_plans(&mut app.session, None).map_err(|e| e.to_string())?;
    if plans.is_empty() {
        return Err(tl!("No music is placed in this project yet: place songs from your music folders (or other music of 45 s or more), then learn").into());
    }
    spawn(tl!("Learning your music choices…"), move |progress| bgm::run_learn(&plans, progress).map(Outcome::Learned).map_err(|e| e.to_string()))
}

fn start_suggest(app: &mut FilmcraftApp) -> Result<(Arc<Mutex<Job>>, (Tick, Tick)), String> {
    if bgm::library(&mut app.session).songs.is_empty() {
        return Err(tl!("Add a music folder and measure its songs first").into());
    }
    let range = bgm::range_p(&app.session, &json!({})).map_err(|e| e.to_string())?;
    let q = app.session.active_sequence().ok_or_else(|| tl!("Open a sequence first").to_string())?;
    let plan = bgm::scene_plan(&app.session, q, range);
    let job = spawn(tl!("Listening to the scene…"), move |progress| bgm::run_scene(&plan, progress).map(Outcome::Scene).map_err(|e| e.to_string()))?;
    Ok((job, range))
}

fn finish(app: &mut FilmcraftApp, st: &mut State, r: Result<Outcome, String>) {
    match r {
        Ok(Outcome::Scanned { keep, measured, failed, removed }) => {
            let n = measured.len();
            match bgm::finish_scan(&mut app.session, keep, measured) {
                Ok(total) => {
                    let mut m = tlf!("{total} songs in the library ({n} measured now)", total = total, n = n);
                    if failed > 0 {
                        m.push_str(&format!(" · {}", tlf!("{failed} files could not be read", failed = failed)));
                    }
                    if removed > 0 {
                        m.push_str(&format!(" · {}", tlf!("{removed} gone from the folders", removed = removed)));
                    }
                    app.ui.status = m;
                }
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        Ok(Outcome::Learned(samples)) => {
            let n = samples.len();
            bgm::add_samples(bgm::library(&mut app.session), samples);
            app.ui.status = match bgm::save(&app.session) {
                Ok(()) => tlf!("Learned {n} music placements from this project", n = n),
                Err(e) => e.to_string(),
            };
        }
        Ok(Outcome::Scene(scene)) => {
            st.picks = bgm::suggest(&mut app.session, &scene, PICKS);
            if st.picks.is_empty() {
                app.ui.status = tl!("No songs to suggest: measure your music folders first").into();
            }
        }
        Err(e) => app.ui.status = e,
    }
}

fn clock(t: Tick) -> String {
    let s = t.seconds().max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn reason_text(r: &str) -> &'static str {
    match r {
        "sound" => tl!("sounds like the music you used for scenes like this"),
        "genre" => tl!("from the folder you often use here"),
        "chosen" => tl!("you used it for a scene like this"),
        "energy" => tl!("tempo fits the scene (nothing learned yet)"),
        "used" => tl!("already in this sequence"),
        _ => "",
    }
}

fn folders(app: &mut FilmcraftApp, ui: &mut egui::Ui, t: &crate::fork_compat::Tokens) {
    ui.label(RichText::new(tl!("Music folders")).strong());
    let list = bgm::library(&mut app.session).folders.clone();
    if list.is_empty() {
        ui.label(
            RichText::new(tl!("Add the folders you keep your background music in. Their subfolder names (Jazz, Funk…) count as genres."))
                .small()
                .color(t.text_dim),
        );
    }
    let mut remove = None;
    for (i, f) in list.iter().enumerate() {
        ui.horizontal(|ui| {
            let r = ui.small_button(tl!("Remove")).on_hover_text(tl!("Remove folder"));
            app.auto.add_response(&format!("bgm.folder.remove.{i}"), &r, tl!("Remove folder"));
            if r.clicked() {
                remove = Some(f.clone());
            }
            ui.label(RichText::new(f).small());
        });
    }
    if let Some(f) = remove
        && let Err(e) = app.session.execute("bgm.folders", json!({"remove": f}))
    {
        app.ui.status = e.to_string();
    }
}

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let t = crate::fork_compat::Tokens::of(ui);
    let mut st = ui.ctx().data(|d| d.get_temp::<State>(state_id())).unwrap_or_default();
    if let Some(job) = st.job.clone() {
        let done = lock(&job).done.take();
        match done {
            Some(r) => {
                st.job = None;
                finish(app, &mut st, r);
            }
            None => ui.ctx().request_repaint_after(std::time::Duration::from_millis(200)),
        }
    }
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 6.0))));
    let ui = &mut child;
    let idle = st.job.is_none();
    egui::ScrollArea::vertical().id_salt("bgm-scroll").auto_shrink([false, false]).show(ui, |ui| {
        folders(app, ui, &t);
        ui.horizontal(|ui| {
            let r = ui.add_enabled(idle, egui::Button::new(tl!("Add Folder…")));
            app.auto.add_response("bgm.addFolder", &r, tl!("Add Folder…"));
            if r.clicked() {
                app.pick_ui_file_dialog(FileDialog::Folder { at: None }, |app, paths| {
                    if let Some(p) = paths.first()
                        && let Err(e) = app.session.execute("bgm.folders", json!({"add": p}))
                    {
                        app.ui.status = e.to_string();
                    }
                });
            }
            let r = ui.add_enabled(idle, egui::Button::new(tl!("Measure Songs")));
            app.auto.add_response("bgm.scan", &r, tl!("Measure Songs"));
            if r.clicked() {
                match start_scan(app) {
                    Ok(j) => st.job = Some(j),
                    Err(e) => app.ui.status = e,
                }
            }
        });
        let (songs, samples, learned) = {
            let lib = bgm::library(&mut app.session);
            (lib.songs.len(), lib.samples.len(), lib.learned())
        };
        ui.label(RichText::new(tlf!("{songs} songs measured · {samples} scenes learned", songs = songs, samples = samples)).small().color(t.text_dim));
        ui.add_space(6.0);
        ui.separator();
        ui.label(RichText::new(tl!("My music choices")).strong());
        ui.label(
            RichText::new(tl!(
                "Learns which music you put under which scenes (talk, laughs, cuts) in the open project. Learn from each finished project once."
            ))
            .small()
            .color(t.text_dim),
        );
        ui.horizontal(|ui| {
            let r = ui.add_enabled(idle, egui::Button::new(tl!("Learn from This Project")));
            app.auto.add_response("bgm.learn", &r, tl!("Learn from This Project"));
            if r.clicked() {
                match start_learn(app) {
                    Ok(j) => st.job = Some(j),
                    Err(e) => app.ui.status = e,
                }
            }
            let r = ui.add_enabled(idle && samples > 0, egui::Button::new(tl!("Forget")));
            app.auto.add_response("bgm.forget", &r, tl!("Forget"));
            if r.clicked()
                && let Err(e) = app.session.execute("bgm.forget", json!({}))
            {
                app.ui.status = e.to_string();
            }
        });
        for (project, seq, n) in &learned {
            let name = std::path::Path::new(project).file_stem().map_or_else(|| tl!("Unsaved project").to_string(), |s| s.to_string_lossy().to_string());
            ui.label(RichText::new(tlf!("{project} › {sequence}: {n} scenes", project = name, sequence = seq, n = n)).small().color(t.text_dim));
        }
        ui.add_space(6.0);
        ui.separator();
        ui.label(RichText::new(tl!("Suggestions")).strong());
        ui.label(RichText::new(tl!("For In to Out, else the selected clips, else 30 seconds from the playhead.")).small().color(t.text_dim));
        ui.horizontal(|ui| {
            let r = ui.add_enabled(idle && app.session.active_sequence().is_some(), egui::Button::new(tl!("Suggest Music")));
            app.auto.add_response("bgm.suggest", &r, tl!("Suggest Music"));
            if r.clicked() {
                match start_suggest(app) {
                    Ok((j, range)) => {
                        st.job = Some(j);
                        st.range = Some(range);
                        st.picks.clear();
                    }
                    Err(e) => app.ui.status = e,
                }
            }
            if let Some((a, b)) = st.range {
                ui.label(RichText::new(format!("{} – {}", clock(a), clock(b))).small().color(t.text_dim));
            }
        });
        if let Some(job) = st.job.clone() {
            let (label, progress) = {
                let g = lock(&job);
                (g.label.clone(), g.progress)
            };
            ui.horizontal(|ui| {
                ui.add(egui::ProgressBar::new(progress).desired_width(160.0).text(label));
                let r = ui.button(tl!("Cancel"));
                app.auto.add_response("bgm.cancel", &r, tl!("Cancel"));
                if r.clicked() {
                    lock(&job).cancel.store(true, Ordering::Relaxed);
                }
            });
        }
        picks(app, ui, &mut st, &t);
    });
    ui.ctx().data_mut(|d| d.insert_temp(state_id(), st));
}

fn picks(app: &mut FilmcraftApp, ui: &mut egui::Ui, st: &mut State, t: &crate::fork_compat::Tokens) {
    let range = st.range;
    for (i, p) in st.picks.clone().iter().enumerate() {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add(egui::ProgressBar::new(p.score).desired_width(42.0).text(format!("{:.0}%", p.score * 100.0)));
            ui.vertical(|ui| {
                ui.label(RichText::new(&p.name).strong());
                let mut info = vec![p.genre.clone()];
                if p.bpm > 0.0 {
                    info.push(format!("{:.0} BPM", p.bpm));
                }
                info.push(clock(Tick::from_seconds_f64(p.seconds)));
                ui.label(RichText::new(info.join(" · ")).small().color(t.text_dim));
                let why: Vec<&str> = p.reasons.iter().map(|r| reason_text(r)).filter(|s| !s.is_empty()).collect();
                if !why.is_empty() {
                    ui.label(RichText::new(why.join(" · ")).small().color(t.text_dim));
                }
                ui.horizontal(|ui| {
                    let r = ui.small_button(tl!("Preview"));
                    app.auto.add_response(&format!("bgm.pick.{i}.preview"), &r, tl!("Preview"));
                    if r.clicked() {
                        preview(app, &p.path);
                    }
                    let r = ui.small_button(tl!("Place"));
                    app.auto.add_response(&format!("bgm.pick.{i}.place"), &r, tl!("Place"));
                    if r.clicked() {
                        place(app, &p.path, range);
                    }
                });
            });
        });
    }
}

/// Open the song in the Source monitor (importing it into the project first).
fn preview(app: &mut FilmcraftApp, path: &str) {
    let r = bgm::item_for(&mut app.session, path).and_then(|item| app.session.execute("source.open", json!({"item": item.0})));
    if let Err(e) = r {
        app.ui.status = e.to_string();
    }
}

fn place(app: &mut FilmcraftApp, path: &str, range: Option<(Tick, Tick)>) {
    let mut req = json!({"path": path});
    if let Some((a, b)) = range {
        req["start"] = json!(a.seconds());
        req["end"] = json!(b.seconds());
    }
    match app.session.execute("bgm.place", req) {
        Ok(v) => {
            let name = PathBuf::from(path.replace('\\', "/")).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            app.ui.status = tlf!("Placed \"{name}\" on {track}", name = name, track = v["track"].as_str().unwrap_or(""));
        }
        Err(e) => app.ui.status = e.to_string(),
    }
}
