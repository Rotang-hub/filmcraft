//! Fork: background music suggestions learned from the user's own edits (`bgm.*`).
//!
//! The music comes from the user's own folders (`bgm.folders`): every song in them is measured
//! once (`bgm.scan`): its tempo, how loud and how even it is, and how bright it sounds, and the
//! name of its folder (often a genre: "Jazz", "Funk"). Nothing is fetched from the internet.
//!
//! **Learning** (`bgm.learn`) looks at the music the user already placed in a project: each run
//! of the same song on a track is a placement. For each placement the scene under it is measured
//! from the other sound (the clips that carry picture: game and camera recordings): how much of
//! it has talk, how loud it gets, how many loud moments (laughs, screams) and cuts per minute
//! ([`Scene`]). A learned sample pairs the scene with the song's sound and folder.
//!
//! **Suggesting** (`bgm.recommend`) measures the scene of a range (In to Out, else the selected
//! clips, else 30 s from the playhead), finds the learned scenes most like it and ranks the
//! library by how close each song sounds to the music used there, how often its folder was
//! chosen for such scenes and whether the song itself was. A song already used in the sequence
//! ranks lower, so the picks vary. With nothing learned yet the ranking follows the scene's
//! energy alone (lively scenes, faster music).
//!
//! The library and the samples are kept in `bgm.json` beside the preferences.
//!
//! Kept in its own file so upstream updates rarely touch it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use filmcraft_media::SharedSource;
use filmcraft_project::{ItemId, Project, Sequence, TrackItem};
use filmcraft_time::Tick;

use crate::auto_cut::{FRAME, LevelJob, frame_count, levels, loud_moments};
use crate::commands::{CommandSpec, NamedKeys, always, bad, has_seq};
use crate::media_pool::MediaPool;
use crate::{EngineError, Result, Services, Session};

pub const FILE: &str = "bgm.json";
const FORMAT: &str = "filmcraft.bgm";
/// Sample rate songs are measured at, and the hop between measurements (≈23 ms).
const RATE: u32 = 11_025;
const HOP: usize = 256;
/// Seconds of each song measured (from 15% in, past most intros).
const MEASURE_SECS: f64 = 90.0;
/// Audio-only media at least this long that is not in the library still counts as music.
const MUSIC_MIN_SECS: f64 = 45.0;
/// Placements shorter than this are not learned.
const MIN_PLACEMENT_SECS: f64 = 5.0;
/// A scene is measured over at most this much of a placement (its start: where the music was chosen).
const SCENE_SECS: f64 = 60.0;
const MAX_FOLDERS: usize = 32;
const MAX_SONGS: usize = 20_000;
const MAX_SAMPLES: usize = 5_000;
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Folder depth searched for songs.
const MAX_DEPTH: usize = 8;
pub const EXTENSIONS: &[&str] = &["mp3", "wav", "m4a", "aac", "flac", "ogg", "opus", "aif", "aiff"];
/// Songs suggested by default.
const DEFAULT_COUNT: usize = 12;
/// Learned scenes a suggestion follows.
const NEIGHBOURS: usize = 7;

/// How a song sounds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sound {
    /// Beats per minute (0: no steady beat found).
    pub bpm: f32,
    /// Average level (dBFS).
    pub loudness: f32,
    /// How much the level moves (dB, standard deviation of 23 ms levels).
    pub dynamics: f32,
    /// Share of high-frequency energy, 0 (dark) to 1 (bright).
    pub brightness: f32,
}

/// One song of the library.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Song {
    pub path: String,
    /// File name without extension ("Louis Adrien - On the Run").
    pub name: String,
    /// Its folder's name ("Jazz").
    pub genre: String,
    pub seconds: f64,
    /// File size and modification time (ms), to see when it changed.
    pub size: u64,
    pub modified: u64,
    pub sound: Sound,
}

/// What a stretch of the edit is like, from its sound and cuts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scene {
    /// Share of the time something is heard well above the background (talk, game action).
    pub talk: f32,
    /// How loud it gets: the 90th percentile level (dBFS).
    pub level: f32,
    /// Loud moments (laughs, screams, bursts) per minute.
    pub peaks: f32,
    /// How much the level moves (dB).
    pub swing: f32,
    /// Picture cuts per minute.
    pub cuts: f32,
}

/// One learned placement: the scene and the music the user chose for it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sample {
    /// The project file it was learned from (empty: unsaved) and the sequence's name.
    pub project: String,
    pub sequence: String,
    /// Where on the sequence, seconds.
    pub start: f64,
    pub seconds: f64,
    pub scene: Scene,
    pub path: String,
    pub name: String,
    pub genre: String,
    pub sound: Sound,
}

/// The music library and what was learned (`bgm.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub format: String,
    pub folders: Vec<String>,
    pub songs: Vec<Song>,
    pub samples: Vec<Sample>,
    /// Read from disk already (or there is no disk).
    #[serde(skip)]
    pub loaded: bool,
}

impl Library {
    /// Learned projects: (project, sequence, samples).
    pub fn learned(&self) -> Vec<(String, String, usize)> {
        let mut out: Vec<(String, String, usize)> = Vec::new();
        for s in &self.samples {
            match out.iter_mut().find(|(p, q, _)| *p == s.project && *q == s.sequence) {
                Some(e) => e.2 += 1,
                None => out.push((s.project.clone(), s.sequence.clone(), 1)),
            }
        }
        out
    }

    pub fn song(&self, path: &str) -> Option<&Song> {
        self.songs.iter().find(|s| same_path(&s.path, path))
    }
}

/// Paths compare without case on Windows-style paths ("D:\…").
fn same_path(a: &str, b: &str) -> bool {
    if a.len() > 1 && a.as_bytes()[1] == b':' { a.eq_ignore_ascii_case(b) } else { a == b }
}

fn file_of(s: &Session) -> Option<PathBuf> {
    s.prefs_path.as_ref().and_then(|p| p.parent()).map(|d| d.join(FILE))
}

/// The library, read from `bgm.json` the first time.
pub fn library(s: &mut Session) -> &mut Library {
    if !s.bgm.loaded {
        let mut lib = file_of(s).and_then(|f| read_file(&f)).unwrap_or_default();
        lib.loaded = true;
        s.bgm = lib;
    }
    &mut s.bgm
}

fn read_file(path: &Path) -> Option<Library> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let lib: Library = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    (lib.format == FORMAT).then_some(lib)
}

/// Write the library to `bgm.json` (nothing without a preferences folder).
pub fn save(s: &Session) -> Result<()> {
    let Some(f) = file_of(s) else { return Ok(()) };
    let mut lib = s.bgm.clone();
    lib.format = FORMAT.into();
    let bytes = serde_json::to_vec(&lib).map_err(|e| EngineError::Other(e.to_string()))?;
    filmcraft_format::atomic_write(&f, &bytes).map_err(|e| EngineError::Other(format!("saving {}: {e}", f.display())))
}

// ---------------------------------------------------------------- songs

/// The song files under `folders` (sorted, at most [`MAX_SONGS`]).
pub fn song_files(folders: &[String]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for f in folders {
        walk(Path::new(f), 0, &mut out);
    }
    out.sort();
    out.dedup();
    out.truncate(MAX_SONGS);
    out
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH || out.len() >= MAX_SONGS {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            walk(&p, depth + 1, out);
        } else if t.is_file() && p.extension().and_then(|x| x.to_str()).is_some_and(|x| EXTENSIONS.contains(&x.to_ascii_lowercase().as_str())) {
            out.push(p);
        }
    }
}

fn stamp(p: &Path) -> (u64, u64) {
    let Ok(m) = std::fs::metadata(p) else { return (0, 0) };
    let ms = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
    (m.len(), ms)
}

fn name_and_genre(p: &Path) -> (String, String) {
    let name = p.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let genre = p.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    (name, genre)
}

/// What a scan has to do: the files to measure, and the songs kept as they are.
pub struct ScanPlan {
    pub measure: Vec<PathBuf>,
    pub keep: Vec<Song>,
    pub removed: usize,
}

/// Compare the folders with the library: new and changed files are measured again.
pub fn scan_plan(lib: &Library) -> ScanPlan {
    let files = song_files(&lib.folders);
    let mut keep = Vec::new();
    let mut measure = Vec::new();
    for f in &files {
        let path = f.to_string_lossy().to_string();
        let (size, modified) = stamp(f);
        match lib.song(&path) {
            Some(s) if s.size == size && s.modified == modified => keep.push(s.clone()),
            _ => measure.push(f.clone()),
        }
    }
    let removed = lib.songs.len().saturating_sub(keep.len());
    ScanPlan { measure, keep, removed }
}

/// Open and measure one song file (None: unreadable or no sound).
pub fn measure_file(media: &MediaPool, services: &dyn Services, path: &Path) -> Option<Song> {
    let p = path.to_string_lossy().to_string();
    let source = media.open_file(&p, services).ok()?;
    let (seconds, sound) = measure_source(&source)?;
    let (name, genre) = name_and_genre(path);
    let (size, modified) = stamp(path);
    Some(Song { path: p, name, genre, seconds, size, modified, sound })
}

/// Measure a song: its length and [`Sound`].
pub fn measure_source(source: &SharedSource) -> Option<(f64, Sound)> {
    let info = source.info();
    if info.audio_streams.is_empty() {
        return None;
    }
    let seconds = info.duration.seconds();
    if !seconds.is_finite() || seconds <= 0.5 {
        return None;
    }
    let start = if seconds > 60.0 { seconds * 0.15 } else { 0.0 };
    let len = MEASURE_SECS.min(seconds - start);
    let frames = (len * RATE as f64) as usize;
    let buf = source.audio_stream(0, (start * RATE as f64) as i64, frames.max(HOP * 8), RATE).ok()?;
    let n = buf.channels.first().map_or(0, Vec::len);
    if n < HOP * 8 {
        return None;
    }
    let chans = buf.channels.len().max(1) as f32;
    let mono: Vec<f32> = (0..n).map(|i| buf.channels.iter().map(|c| c.get(i).copied().unwrap_or(0.0)).sum::<f32>() / chans).collect();
    Some((seconds, sound_of(&mono)))
}

/// [`Sound`] of mono samples at [`RATE`].
pub fn sound_of(x: &[f32]) -> Sound {
    let hops = x.len() / HOP;
    let mut db = Vec::with_capacity(hops);
    let (mut total, mut high) = (0.0f64, 0.0f64);
    let mut prev = 0.0f32;
    for h in 0..hops {
        let mut e = 0.0f64;
        for &v in &x[h * HOP..(h + 1) * HOP] {
            e += f64::from(v) * f64::from(v);
            let d = f64::from(v - prev);
            high += d * d;
            prev = v;
        }
        total += e;
        db.push(if e > 0.0 { (10.0 * (e / HOP as f64).log10()) as f32 } else { -120.0 });
    }
    let loudness = if total > 0.0 { (10.0 * (total / (hops * HOP).max(1) as f64).log10()) as f32 } else { -120.0 };
    // a first difference doubles white noise's energy and nearly removes low tones
    let brightness = if total > 0.0 { ((high / total) / 2.0).clamp(0.0, 1.0) as f32 } else { 0.0 };
    let sounding: Vec<f32> = db.iter().copied().filter(|d| *d > -60.0).collect();
    let dynamics = std_dev(&sounding);
    Sound { bpm: tempo(&db), loudness, dynamics, brightness }
}

fn std_dev(v: &[f32]) -> f32 {
    if v.len() < 2 {
        return 0.0;
    }
    let m = v.iter().sum::<f32>() / v.len() as f32;
    (v.iter().map(|x| (x - m) * (x - m)).sum::<f32>() / v.len() as f32).sqrt()
}

/// Beats per minute from the 23 ms levels: the strongest repeat of the level's rises between 60
/// and 200 BPM, leaning towards 120 as a listener does (0: nothing repeats).
pub fn tempo(db: &[f32]) -> f32 {
    let hop = HOP as f64 / RATE as f64;
    let rises: Vec<f64> = db.windows(2).map(|w| f64::from((w[1] - w[0]).max(0.0))).collect();
    // spread each rise over ±2 hops, so a beat that falls between hops still lines up with itself
    let kernel = [0.25, 0.5, 1.0, 0.5, 0.25];
    let mut onset: Vec<f64> = (0..rises.len())
        .map(|i| kernel.iter().enumerate().filter_map(|(k, w)| (i + k).checked_sub(2).and_then(|j| rises.get(j)).map(|r| r * w)).sum::<f64>() / 2.5)
        .collect();
    if onset.len() < 64 {
        return 0.0;
    }
    let mean = onset.iter().sum::<f64>() / onset.len() as f64;
    // a level that hardly rises (a held tone, a drone) has no beat
    if mean < 0.2 {
        return 0.0;
    }
    onset.iter_mut().for_each(|o| *o -= mean);
    let energy: f64 = onset.iter().map(|o| o * o).sum();
    if energy <= 1e-9 {
        return 0.0;
    }
    let lag_of = |bpm: f64| 60.0 / (bpm * hop);
    let (lo, hi) = (lag_of(200.0).floor() as usize, lag_of(60.0).ceil() as usize);
    let corr = |lag: usize| -> f64 { onset.iter().zip(onset.iter().skip(lag)).map(|(a, b)| a * b).sum::<f64>() / energy };
    let values: Vec<(usize, f64)> = (lo.max(2)..=hi.min(onset.len() / 2)).map(|l| (l, corr(l))).collect();
    let best = values
        .iter()
        .map(|&(l, c)| {
            let bpm = 60.0 / (l as f64 * hop);
            // a log-normal lean towards 120 BPM, one octave wide
            let lean = (-0.5 * ((bpm / 120.0).log2()).powi(2)).exp();
            (l, c, c * lean)
        })
        .max_by(|a, b| a.2.total_cmp(&b.2));
    let Some((lag, c, _)) = best else { return 0.0 };
    if c < 0.05 {
        return 0.0;
    }
    // parabolic peak between lags
    let at = |l: usize| values.iter().find(|v| v.0 == l).map(|v| v.1);
    let shift = match (lag.checked_sub(1).and_then(at), at(lag + 1)) {
        (Some(a), Some(b)) => {
            let d = a - 2.0 * c + b;
            if d.abs() > 1e-12 { (0.5 * (a - b) / d).clamp(-0.5, 0.5) } else { 0.0 }
        }
        _ => 0.0,
    };
    (60.0 / ((lag as f64 + shift) * hop)) as f32
}

// ---------------------------------------------------------------- scenes

/// Is this project item music: a library song, or long audio-only media (not a voice-over)?
pub fn is_music(project: &Project, item: ItemId, lib: &Library) -> bool {
    let Some((_, media, _)) = project.resolve_media(item) else { return false };
    let path = match &media.media {
        filmcraft_project::MediaRef::File { path } => path.as_str(),
        _ => return false,
    };
    if lib.song(path).is_some() {
        return true;
    }
    let info = &media.info;
    info.video.is_none()
        && !info.audio_streams.is_empty()
        && info.duration.seconds() >= MUSIC_MIN_SECS
        && !media_name(path).to_lowercase().starts_with("voice-over")
}

fn media_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

fn media_path(project: &Project, item: ItemId) -> Option<String> {
    let (_, media, _) = project.resolve_media(item)?;
    match &media.media {
        filmcraft_project::MediaRef::File { path } => Some(path.clone()),
        _ => None,
    }
}

/// The level jobs of a scene: every enabled audio clip in `range` whose media has picture (game
/// and camera recordings; music, sound effects and voice-overs are left out). One row per track.
pub fn scene_jobs(s: &Session, seq: &Sequence, range: (Tick, Tick)) -> (Vec<LevelJob>, usize) {
    let mut jobs = Vec::new();
    let mut row = 0usize;
    for t in &seq.audio_tracks {
        let mut used = false;
        for it in t.items.iter().filter(|i| i.enabled && !i.reverse && i.speed > 0.0 && i.speed.is_finite()) {
            if it.end() <= range.0 || it.start >= range.1 {
                continue;
            }
            let Some((_, media, _)) = s.project.resolve_media(it.item) else { continue };
            if media.info.video.is_none() {
                continue;
            }
            let Some(source) = s.source(it.item) else { continue };
            jobs.push(job(row, source, it));
            used = true;
        }
        if used {
            row += 1;
        }
    }
    (jobs, row)
}

fn job(row: usize, source: SharedSource, it: &TrackItem) -> LevelJob {
    LevelJob {
        person: row,
        source,
        stream: it.audio_stream,
        channels: it.source_channels.clone(),
        media_in: it.source_in,
        seq_start: it.start,
        duration: it.duration,
        speed: it.speed,
    }
}

/// Picture cuts per minute in `range`: clip starts inside it on the video tracks.
pub fn cuts_per_minute(seq: &Sequence, range: (Tick, Tick)) -> f32 {
    let mut starts: Vec<i64> =
        seq.video_tracks.iter().flat_map(|t| t.items.iter()).filter(|i| i.enabled && i.start > range.0 && i.start < range.1).map(|i| i.start.0).collect();
    starts.sort_unstable();
    // cuts on several tracks at (almost) the same time are one cut
    let close = Tick::from_seconds_f64(0.1).0;
    starts.dedup_by(|a, b| (*a - *b).abs() <= close);
    let minutes = ((range.1 - range.0).seconds() / 60.0).max(1.0 / 60.0);
    (starts.len() as f64 / minutes) as f32
}

/// [`Scene`] of `range` from its levels (`rows` × frames, dBFS) and its cut rate.
pub fn scene_of(rows: &[Vec<f32>], frames: std::ops::Range<usize>, cuts: f32) -> Scene {
    let n = frames.len();
    if n == 0 {
        return Scene { cuts, level: -120.0, ..Scene::default() };
    }
    let lv: Vec<f32> = frames.map(|f| rows.iter().filter_map(|r| r.get(f).copied()).fold(-120.0f32, f32::max)).collect();
    let mut sorted = lv.clone();
    sorted.sort_by(f32::total_cmp);
    let pct = |p: f64| sorted[((sorted.len() - 1) as f64 * p).round() as usize];
    let floor = pct(0.2);
    let talk = lv.iter().filter(|l| **l > floor + 12.0 && **l > -70.0).count() as f32 / n as f32;
    let minutes = (n as f64 * FRAME / 60.0).max(1.0 / 60.0);
    let peaks = (loud_moments(&lv, 12.0).len() as f64 / minutes) as f32;
    let sounding: Vec<f32> = lv.iter().copied().filter(|l| *l > -90.0).collect();
    Scene { talk, level: pct(0.9), peaks, swing: std_dev(&sounding), cuts }
}

/// Everything to measure the scene of one range, gathered on the calling thread; [`run_scene`]
/// does the decoding (on a worker).
pub struct ScenePlan {
    pub range: (Tick, Tick),
    pub jobs: Vec<LevelJob>,
    pub rows: usize,
    pub cuts: f32,
}

pub fn scene_plan(s: &Session, seq: &Sequence, range: (Tick, Tick)) -> ScenePlan {
    let (jobs, rows) = scene_jobs(s, seq, range);
    ScenePlan { range, jobs, rows, cuts: cuts_per_minute(seq, range) }
}

pub fn run_scene(plan: &ScenePlan, progress: &mut dyn FnMut(usize, usize) -> bool) -> Result<Scene> {
    let lv = levels(&plan.jobs, plan.rows, plan.range, progress)?;
    Ok(scene_of(&lv, 0..frame_count(plan.range), plan.cuts))
}

// ---------------------------------------------------------------- learning

/// One run of the same song on a track.
#[derive(Clone)]
pub struct Placement {
    pub start: Tick,
    pub end: Tick,
    pub path: String,
    /// The song's media (measured when it is not in the library).
    pub source: Option<SharedSource>,
    pub known: Option<Song>,
}

/// The music placements of `seq`.
pub fn placements(s: &Session, seq: &Sequence, lib: &Library) -> Vec<Placement> {
    let mut out: Vec<Placement> = Vec::new();
    for t in &seq.audio_tracks {
        let mut items: Vec<&TrackItem> = t.items.iter().filter(|i| i.enabled && is_music(&s.project, i.item, lib)).collect();
        items.sort_by_key(|i| i.start);
        let mut cur: Option<(ItemId, Placement)> = None;
        let gap = Tick::from_seconds_f64(1.0);
        for it in items {
            let Some(path) = media_path(&s.project, it.item) else { continue };
            if let Some((id, p)) = cur.as_mut()
                && *id == it.item
                && it.start <= p.end + gap
            {
                p.end = p.end.max(it.end());
                continue;
            }
            if let Some((_, p)) = cur.take() {
                out.push(p);
            }
            let known = lib.song(&path).cloned();
            let source = if known.is_none() { s.source(it.item) } else { None };
            cur = Some((it.item, Placement { start: it.start, end: it.end(), path, source, known }));
        }
        if let Some((_, p)) = cur {
            out.push(p);
        }
    }
    out.retain(|p| (p.end - p.start).seconds() >= MIN_PLACEMENT_SECS);
    out.sort_by_key(|p| p.start);
    out
}

/// Everything to learn from one sequence, gathered on the calling thread; [`run_learn`] measures.
pub struct LearnPlan {
    pub project: String,
    pub sequence: String,
    pub placements: Vec<Placement>,
    pub scenes: Vec<ScenePlan>,
}

/// The plans of the sequences to learn from: `which` names one (name or id), else every sequence
/// with music placed in it.
pub fn learn_plans(s: &mut Session, which: Option<&Value>) -> Result<Vec<LearnPlan>> {
    let lib = library(s).clone();
    let ids: Vec<ItemId> = match which {
        Some(v) => vec![crate::auto_cut_style::sequence_by(&s.project, Some(v))?],
        None => {
            let mut v: Vec<ItemId> =
                s.project.items.iter().filter(|(_, it)| matches!(it.kind, filmcraft_project::ItemKind::Sequence(_))).map(|(id, _)| *id).collect();
            v.sort();
            v
        }
    };
    let project = s.path.clone().unwrap_or_default();
    let mut out = Vec::new();
    for id in ids {
        let (Some(seq), Some(item)) = (s.project.sequence(id), s.project.item(id)) else { continue };
        let placements = placements(s, seq, &lib);
        if placements.is_empty() {
            continue;
        }
        let scenes = placements.iter().map(|p| scene_plan(s, seq, (p.start, p.end.min(p.start + Tick::from_seconds_f64(SCENE_SECS))))).collect();
        out.push(LearnPlan { project: project.clone(), sequence: item.name.clone(), placements, scenes });
    }
    Ok(out)
}

/// Measure the plans' scenes (and the songs not in the library) into samples.
pub fn run_learn(plans: &[LearnPlan], progress: &mut dyn FnMut(usize, usize) -> bool) -> Result<Vec<Sample>> {
    let total: usize = plans.iter().map(|p| p.placements.len()).sum();
    let mut done = 0usize;
    let mut out = Vec::new();
    let mut measured: HashMap<String, Option<Song>> = HashMap::new();
    for plan in plans {
        for (p, sp) in plan.placements.iter().zip(&plan.scenes) {
            if !progress(done, total) {
                return Err(EngineError::Other("cancelled".into()));
            }
            done += 1;
            let song = match &p.known {
                Some(s) => Some(s.clone()),
                None => measured
                    .entry(p.path.clone())
                    .or_insert_with(|| {
                        let (seconds, sound) = measure_source(p.source.as_ref()?)?;
                        let (name, genre) = name_and_genre(Path::new(&p.path.replace('\\', "/")));
                        Some(Song { path: p.path.clone(), name, genre, seconds, sound, ..Song::default() })
                    })
                    .clone(),
            };
            let Some(song) = song else { continue };
            let scene = run_scene(sp, &mut |_, _| true)?;
            out.push(Sample {
                project: plan.project.clone(),
                sequence: plan.sequence.clone(),
                start: p.start.seconds(),
                seconds: (p.end - p.start).seconds(),
                scene,
                path: song.path,
                name: song.name,
                genre: song.genre,
                sound: song.sound,
            });
        }
    }
    Ok(out)
}

/// Keep `samples`, replacing what was learned before from the same project and sequences.
pub fn add_samples(lib: &mut Library, samples: Vec<Sample>) {
    let fresh: HashSet<(String, String)> = samples.iter().map(|s| (s.project.clone(), s.sequence.clone())).collect();
    lib.samples.retain(|s| !fresh.contains(&(s.project.clone(), s.sequence.clone())));
    lib.samples.extend(samples);
    let over = lib.samples.len().saturating_sub(MAX_SAMPLES);
    lib.samples.drain(..over);
}

// ---------------------------------------------------------------- suggestions

/// One suggested song.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pick {
    pub path: String,
    pub name: String,
    pub genre: String,
    pub seconds: f64,
    pub bpm: f32,
    /// 0–1: how well it fits.
    pub score: f32,
    /// Why: "sound" (sounds like the music used in such scenes), "genre" (its folder is the usual
    /// choice there), "chosen" (the user picked this song for such a scene), "energy" (nothing
    /// learned: the tempo fits the scene's energy), "used" (already in this sequence: ranked lower).
    pub reasons: Vec<&'static str>,
}

/// How far apart two scenes are (each feature over a typical spread).
fn scene_distance(a: &Scene, b: &Scene) -> f32 {
    let d = [(a.talk - b.talk) / 0.2, (a.level - b.level) / 6.0, (a.peaks - b.peaks) / 2.5, (a.swing - b.swing) / 4.0, (a.cuts - b.cuts) / 6.0];
    d.iter().map(|x| x * x).sum::<f32>().sqrt()
}

/// Tempo distance in octaves, a double or half tempo counting nearly as close.
fn tempo_distance(a: f32, b: f32) -> f32 {
    if a <= 0.0 || b <= 0.0 {
        return 0.5;
    }
    let r = (a / b).log2();
    r.abs().min((r - 1.0).abs() + 0.15).min((r + 1.0).abs() + 0.15)
}

fn sound_distance(a: &Sound, b: &Sound) -> f32 {
    let d = [tempo_distance(a.bpm, b.bpm) / 0.12, (a.loudness - b.loudness) / 5.0, (a.dynamics - b.dynamics) / 3.0, (a.brightness - b.brightness) / 0.08];
    d.iter().map(|x| x * x).sum::<f32>().sqrt()
}

/// The music a scene calls for, from the learned samples: the weighted sound of the closest
/// scenes' music, and the weight of each folder and song there.
struct Target {
    sound: Sound,
    genres: HashMap<String, f32>,
    songs: HashMap<String, f32>,
}

fn target(samples: &[Sample], scene: &Scene) -> Option<Target> {
    if samples.is_empty() {
        return None;
    }
    let mut near: Vec<(f32, &Sample)> = samples.iter().map(|s| (scene_distance(&s.scene, scene), s)).collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.truncate(NEIGHBOURS);
    let weights: Vec<f32> = near.iter().map(|(d, _)| (-0.5 * d * d).exp().max(1e-3)).collect();
    let total: f32 = weights.iter().sum();
    let mut sound = Sound::default();
    let mut log_bpm = 0.0f32;
    let mut bpm_w = 0.0f32;
    let mut genres: HashMap<String, f32> = HashMap::new();
    let mut songs: HashMap<String, f32> = HashMap::new();
    for ((_, s), w) in near.iter().zip(&weights) {
        let w = w / total;
        if s.sound.bpm > 0.0 {
            log_bpm += w * s.sound.bpm.log2();
            bpm_w += w;
        }
        sound.loudness += w * s.sound.loudness;
        sound.dynamics += w * s.sound.dynamics;
        sound.brightness += w * s.sound.brightness;
        *genres.entry(s.genre.clone()).or_default() += w;
        *songs.entry(s.path.clone()).or_default() += w;
    }
    sound.bpm = if bpm_w > 0.0 { (log_bpm / bpm_w).exp2() } else { 0.0 };
    Some(Target { sound, genres, songs })
}

/// A scene's energy 0–1 (nothing learned: lively scenes get faster music).
fn energy(scene: &Scene) -> f32 {
    ((scene.peaks / 4.0).min(1.0) + (scene.cuts / 12.0).min(1.0) + scene.talk.min(1.0)) / 3.0
}

/// Rank `lib`'s songs for `scene`; `used` are the song paths already in the sequence.
pub fn recommend(lib: &Library, scene: &Scene, used: &HashSet<String>, count: usize) -> Vec<Pick> {
    let t = target(&lib.samples, scene);
    let mut picks: Vec<Pick> = lib
        .songs
        .iter()
        .map(|song| {
            let mut reasons = Vec::new();
            let mut score = match &t {
                Some(t) => {
                    let fit = (-0.5 * sound_distance(&song.sound, &t.sound).powi(2) / 4.0).exp();
                    let genre = t.genres.get(&song.genre).copied().unwrap_or(0.0);
                    let chosen = t.songs.iter().find(|(p, _)| same_path(p, &song.path)).map_or(0.0, |(_, w)| *w);
                    if fit > 0.5 {
                        reasons.push("sound");
                    }
                    if genre >= 0.3 {
                        reasons.push("genre");
                    }
                    if chosen >= 0.15 {
                        reasons.push("chosen");
                    }
                    0.55 * fit + 0.3 * genre + 0.15 * (chosen / 0.5).min(1.0)
                }
                None => {
                    let want = 80.0 + 70.0 * energy(scene);
                    reasons.push("energy");
                    (-0.5 * (tempo_distance(song.sound.bpm, want) / 0.15).powi(2)).exp()
                }
            };
            if used.iter().any(|u| same_path(u, &song.path)) {
                score *= 0.5;
                reasons.push("used");
            }
            Pick {
                path: song.path.clone(),
                name: song.name.clone(),
                genre: song.genre.clone(),
                seconds: song.seconds,
                bpm: song.sound.bpm,
                score: score.clamp(0.0, 1.0),
                reasons,
            }
        })
        .collect();
    picks.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.name.cmp(&b.name)));
    picks.truncate(count);
    picks
}

/// The song paths already placed in `seq`.
pub fn used_songs(project: &Project, seq: &Sequence, lib: &Library) -> HashSet<String> {
    seq.audio_tracks.iter().flat_map(|t| t.items.iter()).filter(|i| is_music(project, i.item, lib)).filter_map(|i| media_path(project, i.item)).collect()
}

/// The range to suggest music for: `start`/`end` (seconds), else In to Out, else the selected
/// clips, else 30 s from the playhead.
pub fn range_p(s: &Session, p: &Value) -> Result<(Tick, Tick)> {
    let q = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let secs = |k: &str| p.get(k).and_then(Value::as_f64).map(Tick::from_seconds_f64);
    let r = if let (Some(a), Some(b)) = (secs("start"), secs("end")) {
        (a, b)
    } else if let (Some(a), Some(b)) = (q.mark_in, q.mark_out)
        && b > a
    {
        (a, b)
    } else {
        let sel: Vec<&TrackItem> = s.state.selection.iter().filter_map(|c| q.find_item(*c).map(|x| x.1)).collect();
        match (sel.iter().map(|i| i.start).min(), sel.iter().map(|i| i.end()).max()) {
            (Some(a), Some(b)) => (a, b),
            _ => {
                let a = s.playhead();
                (a, a + Tick::from_seconds_f64(30.0))
            }
        }
    };
    let end = r.1.min(q.duration());
    if end <= r.0 {
        return Err(bad("bgm.recommend", "the range is empty (set In and Out, select clips, or move the playhead before the end)"));
    }
    Ok((r.0.max(Tick::ZERO), end))
}

// ---------------------------------------------------------------- commands

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

fn folders_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let lib = library(s);
    let mut folders = lib.folders.clone();
    if p.get("set").is_some() {
        folders = strings(p.get("set"));
    }
    if let Some(a) = p.get("add").and_then(Value::as_str)
        && !folders.iter().any(|f| same_path(f, a))
    {
        folders.push(a.to_string());
    }
    if let Some(r) = p.get("remove").and_then(Value::as_str) {
        folders.retain(|f| !same_path(f, r));
    }
    folders.retain(|f| !f.trim().is_empty());
    folders.truncate(MAX_FOLDERS);
    let changed = folders != lib.folders;
    lib.folders = folders.clone();
    if changed {
        save(s)?;
    }
    Ok(json!({"folders": folders}))
}

/// Put a finished scan into the library.
pub fn finish_scan(s: &mut Session, mut keep: Vec<Song>, measured: Vec<Song>) -> Result<usize> {
    keep.extend(measured);
    keep.sort_by(|a, b| a.genre.cmp(&b.genre).then_with(|| a.name.cmp(&b.name)));
    let n = keep.len();
    library(s).songs = keep;
    save(s)?;
    Ok(n)
}

fn scan_cmd(s: &mut Session, _: &Value) -> Result<Value> {
    let plan = scan_plan(library(s));
    if library(s).folders.is_empty() {
        return Err(bad("bgm.scan", "add a music folder first (bgm.folders {\"add\": path})"));
    }
    let (media, services) = (s.media.clone(), s.services.clone());
    let mut measured = Vec::new();
    let mut failed = Vec::new();
    for f in &plan.measure {
        match measure_file(&media, &*services, f) {
            Some(song) => measured.push(song),
            None => failed.push(f.to_string_lossy().to_string()),
        }
    }
    let added = measured.len();
    let songs = finish_scan(s, plan.keep, measured)?;
    Ok(json!({"songs": songs, "measured": added, "removed": plan.removed, "failed": failed}))
}

fn song_json(x: &Song) -> Value {
    json!({"path": x.path, "name": x.name, "genre": x.genre, "seconds": x.seconds, "bpm": x.sound.bpm, "loudness": x.sound.loudness, "dynamics": x.sound.dynamics, "brightness": x.sound.brightness})
}

fn library_cmd(s: &mut Session, _: &Value) -> Result<Value> {
    let lib = library(s);
    let learned: Vec<Value> = lib.learned().into_iter().map(|(p, q, n)| json!({"project": p, "sequence": q, "samples": n})).collect();
    Ok(json!({"folders": lib.folders, "songs": lib.songs.iter().map(song_json).collect::<Vec<_>>(), "samples": lib.samples.len(), "learned": learned}))
}

fn learn_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let plans = learn_plans(s, p.get("sequence"))?;
    if plans.is_empty() {
        return Err(bad("bgm.learn", "no music is placed in this project yet (a library song, or audio-only media of 45 s or more)"));
    }
    let samples = run_learn(&plans, &mut |_, _| true)?;
    let n = samples.len();
    let seqs: Vec<String> = plans.iter().map(|p| p.sequence.clone()).collect();
    add_samples(library(s), samples);
    save(s)?;
    Ok(json!({"samples": n, "sequences": seqs, "total": s.bgm.samples.len()}))
}

fn forget_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let lib = library(s);
    let before = lib.samples.len();
    match p.get("project").and_then(Value::as_str) {
        Some(pr) => lib.samples.retain(|x| x.project != pr),
        None => lib.samples.clear(),
    }
    let n = before - lib.samples.len();
    save(s)?;
    Ok(json!({"forgotten": n}))
}

fn scene_json(x: &Scene) -> Value {
    json!({"talk": x.talk, "level": x.level, "peaks": x.peaks, "swing": x.swing, "cuts": x.cuts})
}

/// The suggestion for a measured scene of the active sequence.
pub fn suggest(s: &mut Session, scene: &Scene, count: usize) -> Vec<Pick> {
    let lib = library(s).clone();
    let used = s.active_sequence().map(|q| used_songs(&s.project, q, &lib)).unwrap_or_default();
    recommend(&lib, scene, &used, count)
}

fn recommend_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    if library(s).songs.is_empty() {
        return Err(bad("bgm.recommend", "the music library is empty: add a folder and scan it (bgm.folders, bgm.scan)"));
    }
    let range = range_p(s, p)?;
    let q = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let plan = scene_plan(s, q, range);
    let scene = run_scene(&plan, &mut |_, _| true)?;
    let count = p.get("count").and_then(Value::as_u64).map_or(DEFAULT_COUNT, |c| c.clamp(1, 100) as usize);
    let picks = suggest(s, &scene, count);
    Ok(json!({"start": range.0.0, "end": range.1.0, "scene": scene_json(&scene), "learned": s.bgm.samples.len(), "picks": picks}))
}

/// The audio track music usually goes on in the active sequence: the one with the most music
/// clips ("new" when none has any).
pub fn music_track(s: &mut Session) -> String {
    let lib = library(s).clone();
    let Some(q) = s.active_sequence() else { return "new".into() };
    q.audio_tracks
        .iter()
        .enumerate()
        .map(|(i, t)| (i, t.items.iter().filter(|it| is_music(&s.project, it.item, &lib)).count()))
        .filter(|(_, n)| *n > 0)
        .max_by_key(|(i, n)| (*n, std::cmp::Reverse(*i)))
        .map_or_else(|| "new".into(), |(i, _)| format!("A{}", i + 1))
}

/// The project item of a file, importing it when it is not in the project yet.
pub fn item_for(s: &mut Session, path: &str) -> Result<ItemId> {
    let found = s.project.items.iter().find(|(_, it)| matches!(&it.kind, filmcraft_project::ItemKind::Media(m) if matches!(&m.media, filmcraft_project::MediaRef::File { path: p } if same_path(p, path)))).map(|(id, _)| *id);
    if let Some(id) = found {
        return Ok(id);
    }
    let r = s.execute("file.import", json!({"paths": [path]}))?;
    r["items"].as_array().and_then(|a| a.first()).and_then(Value::as_u64).map(ItemId).ok_or_else(|| bad("bgm.place", format!("could not import {path}")))
}

fn place_cmd(s: &mut Session, p: &Value) -> Result<Value> {
    let path = p.get("path").and_then(Value::as_str).ok_or_else(|| bad("bgm.place", "need `path`"))?.to_string();
    let range = range_p(s, p)?;
    let track = p.get("track").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| music_track(s));
    let item = item_for(s, &path)?;
    let len = s.project.item(item).map(|i| i.duration()).unwrap_or(Tick::ZERO);
    let mut req = json!({"item": item.0, "audioTrack": track, "time": range.0.0, "video": false, "audio": true});
    let want = range.1 - range.0;
    if len > Tick::ZERO && want < len {
        req["duration"] = json!(want.0);
    }
    let r = s.execute("timeline.place", req)?;
    // "new" made a track: name the one it went on
    let track = if track == "new" { music_track(s) } else { track };
    Ok(json!({"item": item.0, "track": track, "start": range.0.0, "placed": r}))
}

fn spec(
    id: &'static str,
    label: &'static str,
    params: &'static str,
    enabled: fn(&Session) -> std::result::Result<(), String>,
    run: fn(&mut Session, &Value) -> Result<Value>,
    journal: bool,
) -> CommandSpec {
    CommandSpec { id, label, menu: &[], shortcut: None, params, enabled, run, journal, named: NamedKeys::NONE }
}

pub fn commands() -> Vec<CommandSpec> {
    vec![
        spec("bgm.folders", "Music Suggestion Folders", r#"{"set":[path]?,"add":path?,"remove":path?}"#, always, folders_cmd, false),
        spec("bgm.scan", "Measure the Music Folders", "{}", always, scan_cmd, false),
        spec("bgm.library", "Music Library", "{}", always, library_cmd, false),
        spec("bgm.learn", "Learn Music Choices from This Project", r#"{"sequence":name|id?}"#, always, learn_cmd, false),
        spec("bgm.forget", "Forget Learned Music Choices", r#"{"project":path?}"#, always, forget_cmd, false),
        spec("bgm.recommend", "Suggest Music", r#"{"start":seconds?,"end":seconds?,"count":12?}"#, has_seq, recommend_cmd, false),
        spec("bgm.place", "Place Suggested Music", r#"{"path":str,"start":seconds?,"end":seconds?,"track":"A14"|"new"?}"#, has_seq, place_cmd, true),
    ]
}

/// The shared pieces a worker thread needs to measure songs.
pub fn opener(s: &Session) -> (Arc<MediaPool>, Arc<dyn Services>) {
    (s.media.clone(), s.services.clone())
}

#[cfg(test)]
#[path = "bgm_tests.rs"]
mod tests;
