mod studio;
use crate::{
    color::Lut,
    edit::Edit,
    media::{self, Clip, Decoder, Process},
};
use anyhow::{Context, Result};
use rosmo::library::{self, Folder};
use rune::{Key, KeyEvent, Pixels, Tx};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

pub struct Item {
    pub path: PathBuf,
    pub cover: Pixels,
    pub bad: bool,
    requested: bool,
}
pub struct Job {
    pub still: bool,
    pub started: Instant,
    pub done: usize,
    pub total: usize,
    pub cancel: Arc<AtomicBool>,
}
type Preview = ((usize, usize), Vec<u8>);
type History = (Edit, Option<Arc<Lut>>);
enum Event {
    ShotTrack(
        Arc<rosmo::sequence::Timeline>,
        usize,
        crate::track::Tool,
        Result<Box<rosmo::sequence::Timeline>>,
    ),
    Board(usize, Box<Edit>, Result<Box<Edit>>),
    Tracking(
        usize,
        Box<Edit>,
        crate::track::Tool,
        Result<crate::track::Track>,
    ),
    Music(usize, PathBuf, Option<f32>, Result<f32>),
    Loaded(usize, Result<Arc<Clip>>),
    Cover(PathBuf, Result<Vec<u8>>),
    Tile(usize, usize, Vec<u8>),
    StripDone(usize),
    Draw(usize, usize, bool, bool, Result<Preview>),
    Progress(usize),
    Done(Result<PathBuf>),
}
struct Request {
    hq: bool,
    proxy: bool,
    generation: usize,
    seq: usize,
    frame: usize,
    clip: Arc<Clip>,
    edit: Edit,
    lut: Option<Arc<Lut>>,
}
fn worker(rx: Receiver<Request>, tx: Sender<Event>) {
    let mut decoder: Option<Decoder> = None;
    let mut last = (0, false);
    while let Ok(mut req) = rx.recv() {
        for newer in rx.try_iter() {
            req = newer
        }
        let c = &req.clip;
        let f = req.frame;
        let mut draw = || -> Result<Preview> {
            if (req.generation, req.proxy) != last
                || decoder.as_ref().is_none_or(|d| !d.can_display(f))
            {
                drop(decoder.take());
                decoder = Some(if req.proxy {
                    Decoder::new(c, f, false)?
                } else {
                    Decoder::monitor(c, f)?
                });
                last = (req.generation, req.proxy);
            }
            let dims = req.edit.monitor(req.hq, req.proxy);
            let data =
                decoder
                    .as_mut()
                    .unwrap()
                    .display(c, f, &req.edit, req.lut.as_deref(), dims)?;
            Ok((dims, data))
        };
        let result = draw();
        if result.is_err() {
            decoder = None
        }
        if tx
            .send(Event::Draw(
                req.generation,
                req.seq,
                req.hq,
                req.proxy,
                result,
            ))
            .is_err()
        {
            break;
        }
    }
}

pub struct TrackMark {
    pub shot: Option<usize>,
    pub frame: usize,
    pub path: std::sync::Weak<Vec<[f32; 4]>>,
}

pub struct State {
    pub markers: crate::ui::markers::Panel,
    pub guide: Option<crate::ui::guide::Guide>,
    pub studio: studio::Studio,
    pub project: Option<PathBuf>,
    pub projects: bool,
    pub recent: Vec<library::Recent>,
    pub project_name: rune::TextEdit,
    pub project_parent: Option<PathBuf>,
    pub project_error: String,
    pub items: Vec<Item>,
    pub selected: Option<usize>,
    pub clip: Option<Arc<Clip>>,
    pub edit: Edit,
    pub frame: usize,
    pub monitor: Pixels,
    pub histogram: Pixels,
    pub strip: Vec<Pixels>,
    pub tab: u8,
    pub before: bool,
    pub muted: bool,
    pub status: String,
    pub job: Option<Job>,
    pub undo: Vec<History>,
    pub redo: Vec<History>,
    pub playing: Option<(Instant, usize)>,
    audition: Option<(usize, usize)>,
    pub ready: bool,
    pub hq: bool,
    pub proxy: bool,
    pub guides: u8,
    pub focus: bool,
    pub band: usize,
    pub detail_frame: Option<usize>,
    pub menu: Option<(f32, f32, usize)>,
    pub magnification: f32,
    wheel_at: Option<Instant>,
    detail_due: Option<Instant>,
    proxy_draw: Sender<Request>,
    scrub_at: Option<Instant>,
    pub rendered: Option<(usize, usize)>,
    cover_jobs: [Sender<PathBuf>; 2],
    audio: Vec<Process>,
    pub armed: bool,
    pub search: Option<[f32; 3]>,
    pub track_tool: crate::track::Tool,
    pub repair_quarters: i32,
    pub track_mark: Option<TrackMark>,
    pub model: Option<Arc<crate::extensions::Model>>,
    pub assisted: bool,
    pub selection: Option<[f32; 4]>,
    pub show_box: bool,
    pub moves_open: bool,
    pub fx_open: bool,
    pub key_panel: crate::ui::keys::Panel,
    pub curve_open: bool,
    pub curve_drag: Option<crate::ui::connection::Draft>,
    pub fx_hover: Option<rosmo::effects::Kind>,
    pub zoom: usize,
    pub left: usize,
    pub live: Option<[f32; 4]>,
    sound_due: Option<Instant>,
    pub music_len: f32,
    music_pending: bool,
    lut: Option<Arc<Lut>>,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    draw: Sender<Request>,
    generation: usize,
    seq: usize,
    pending: bool,
    loading: bool,
    covers: usize,
    strip_busy: bool,
    strip_id: usize,
    strip_window: (usize, usize),
    strip_due: Option<((usize, usize), Instant)>,
    stop_strip: Arc<AtomicBool>,
    dirty: Option<Instant>,
    pub headless: bool,
}

fn config_path(path: &Path) -> PathBuf {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    path.hash(&mut h);
    crate::extensions::data_dir()
        .join("edits")
        .join(format!("{:016x}.json", h.finish()))
}
pub(crate) fn read_edit(root: Option<&Path>, path: &Path, frames: usize) -> Result<Edit> {
    let dest = root
        .map(|r| Folder::edit_path(r, path))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| config_path(path));
    let e: Edit = if dest.exists() {
        serde_json::from_slice(&fs::read(dest)?)?
    } else {
        Edit::new(frames)
    };
    e.validate(frames)?;
    Ok(e)
}
pub fn saved(path: &Path, frames: usize) -> Result<History> {
    let e = read_edit(path.parent(), path, frames)?;
    let lut = e
        .lut
        .as_deref()
        .map(Lut::read)
        .transpose()
        .context("Could not load saved LUT")?;
    Ok((e, lut))
}
fn save(root: Option<&Path>, path: &Path, e: &Edit) -> Result<()> {
    let dest = if let Some(r) = root {
        anyhow::ensure!(r.is_dir(), "Project folder unavailable");
        Folder::edit_path(r, path)
    } else {
        config_path(path)
    };
    let dir = dest.parent().unwrap();
    fs::create_dir_all(dir)?;
    rosmo::project::write(&dest, e, true)
}

impl Drop for State {
    fn drop(&mut self) {
        self.flush();
        self.stop_strip.store(true, Ordering::Relaxed);
        if let Some(job) = &self.job {
            job.cancel.store(true, Ordering::Relaxed)
        }
    }
}
impl State {
    pub fn init() -> Self {
        let (tx, rx) = mpsc::channel();
        let (draw, requests) = mpsc::channel();
        let events = tx.clone();
        thread::spawn(move || worker(requests, events));
        let (proxy_draw, rx_proxy) = mpsc::channel();
        let out = tx.clone();
        thread::spawn(move || worker(rx_proxy, out));
        let cover_jobs = std::array::from_fn(|_| {
            let (jobs, rx) = mpsc::channel::<PathBuf>();
            let tx = tx.clone();
            thread::spawn(move || {
                while let Ok(path) = rx.recv() {
                    let pic = media::cover(&path);
                    if tx.send(Event::Cover(path, pic)).is_err() {
                        break;
                    }
                }
            });
            jobs
        });
        let headless = cfg!(any(debug_assertions, feature = "tooling"))
            && std::env::args().any(|a| matches!(a.as_str(), "--snap" | "--tree" | "--script"));
        let mut s = Self {
            studio: studio::Studio::new(PathBuf::new(), headless),
            project: None,
            projects: true,
            recent: library::recent(),
            guide: None,
            markers: Default::default(),
            project_name: rune::TextEdit::new(""),
            project_parent: None,
            project_error: String::new(),
            items: vec![],
            selected: None,
            clip: None,
            edit: Edit::new(1),
            frame: 0,
            monitor: Pixels::new(),
            histogram: Pixels::new(),
            strip: vec![],
            tab: 0,
            before: false,
            muted: true,
            status: String::new(),
            job: None,
            undo: vec![],
            redo: vec![],
            playing: None,
            audition: None,
            ready: false,
            hq: true,
            proxy: false,
            guides: 1,
            focus: false,
            band: 0,
            detail_frame: None,
            menu: None,
            magnification: 1.,
            wheel_at: None,
            detail_due: None,
            proxy_draw,
            scrub_at: None,
            rendered: None,
            cover_jobs,
            audio: vec![],
            armed: false,
            search: None,
            track_tool: Default::default(),
            repair_quarters: 4,
            track_mark: None,
            model: crate::extensions::Model::installed(),
            assisted: true,
            selection: None,
            show_box: false,
            moves_open: false,
            fx_open: false,
            key_panel: Default::default(),
            curve_open: false,
            curve_drag: None,
            fx_hover: None,
            zoom: 1,
            left: 0,
            live: None,
            sound_due: None,
            music_len: 0.,
            music_pending: false,
            lut: None,
            tx,
            rx,
            draw,
            generation: 0,
            seq: 0,
            pending: false,
            loading: false,
            covers: 0,
            strip_busy: false,
            strip_id: 0,
            strip_window: (0, 0),
            strip_due: None,
            stop_strip: Arc::default(),
            dirty: None,
            headless,
        };
        let paths: Vec<_> = rune::extra_args()
            .iter()
            .map(PathBuf::from)
            .filter(|p| p.exists())
            .collect();
        if !paths.is_empty() && !cfg!(test) {
            if paths[0].is_dir() {
                s.open_folder(&paths[0]);
            } else if let Some(parent) = paths[0]
                .canonicalize()
                .ok()
                .and_then(|p| p.parent().map(Path::to_owned))
            {
                // Direct launch keeps the source directory as the destination.
                s.activate(
                    Ok(Folder {
                        root: parent,
                        videos: paths
                            .into_iter()
                            .filter_map(|p| p.canonicalize().ok())
                            .collect(),
                    }),
                    None,
                );
            }
        }
        if headless {
            let start = Instant::now();
            while s.busy() && start.elapsed().as_secs() < 45 {
                if let Ok(event) = s.rx.recv_timeout(Duration::from_millis(100)) {
                    s.apply(event)
                }
            }
        }
        s
    }
    pub fn manage(&mut self) {
        self.studio.stop();
        self.pause();
        self.flush();
        self.menu = None;
        self.project_error.clear();
        self.projects = true;
    }
    pub fn project_base(&self) -> Result<PathBuf> {
        self.project_parent
            .clone()
            .map_or_else(library::documents, Ok)
    }
    pub fn reveal(&mut self) {
        if let Some(path) = &self.project {
            let command = if cfg!(target_os = "macos") {
                "open"
            } else {
                "xdg-open"
            };
            let result = std::process::Command::new(command).arg(path).spawn();
            match result {
                Ok(mut child) => {
                    thread::spawn(move || child.wait());
                }
                Err(e) => self.status = e.to_string(),
            }
        }
    }
    pub fn new_project(&mut self) {
        let folder = self
            .project_base()
            .and_then(|base| Folder::create(&base, &self.project_name.text));
        self.activate(folder, None)
    }
    pub fn open_folder(&mut self, path: &Path) {
        self.activate(Folder::open(path, &[]), None)
    }
    pub fn import(&mut self, paths: &[PathBuf]) {
        let Some(first) = paths.first() else { return };
        if first.is_dir() {
            self.open_folder(first);
            return;
        }
        let root = if self.projects {
            None
        } else {
            self.project.clone()
        };
        let result = (|| {
            let root = if let Some(root) = root {
                root
            } else {
                let name = if self.project_name.text.trim().is_empty() {
                    first
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                } else {
                    self.project_name.text.clone()
                };
                Folder::create(&self.project_base()?, &name)?.root
            };
            Folder::open(&root, paths)
        })();
        self.activate(result, first.canonicalize().ok())
    }
    fn activate(&mut self, folder: Result<Folder>, preferred: Option<PathBuf>) {
        let folder = match folder {
            Ok(f) => f,
            Err(err) => {
                self.project_error = format!("{err:#}");
                self.status = self.project_error.clone();
                return;
            }
        };
        self.flush();
        if self.dirty.is_some() {
            self.project_error = self.status.clone();
            return;
        }
        self.status.clear();
        if !self.headless {
            match folder.remember() {
                Ok(rows) => self.recent = rows,
                Err(e) => self.status = format!("Could not update recent projects · {e}"),
            }
        }
        let same = self.project.as_ref() == Some(&folder.root);
        let sequence = same && self.studio.active;
        if !same {
            self.markers = Default::default();
            self.studio = studio::Studio::new(folder.root.clone(), self.headless);
        }
        self.project = Some(folder.root);
        self.projects = false;
        self.project_name = rune::TextEdit::new("");
        self.project_parent = None;
        self.project_error.clear();
        self.items = folder
            .videos
            .into_iter()
            .map(|path| Item {
                path,
                cover: Pixels::new(),
                bad: false,
                requested: false,
            })
            .collect();
        let index = self
            .items
            .iter()
            .position(|item| Some(&item.path) == preferred.as_ref())
            .unwrap_or(0);
        self.tab = 0;
        self.focus = false;
        if self.headless {
            for i in 0..self.items.len().min(8) {
                self.request_cover(i);
            }
        }
        if sequence
            || (!same && rosmo::sequence::Timeline::path(self.project.as_ref().unwrap()).is_file())
        {
            // Open the sequence directly. The clip editor starts its own
            // decoder and filmstrip only when the user switches to it.
            self.select(self.items.len());
            self.workspace(true);
        } else {
            self.select(index);
        }
    }
    pub fn request_cover(&mut self, i: usize) {
        let Some(item) = self.items.get_mut(i) else {
            return;
        };
        if !item.requested && self.cover_jobs[i % 2].send(item.path.clone()).is_ok() {
            item.requested = true;
            self.covers += 1;
        }
    }
    pub fn select(&mut self, i: usize) {
        self.flush();
        if self.dirty.is_some() {
            return;
        }
        self.pause();
        self.stop_strip.store(true, Ordering::Relaxed);
        self.key_panel.clear();
        self.curve_drag = None;
        self.generation += 1;
        self.armed = false;
        self.selection = None;
        self.show_box = false;
        self.live = None;
        self.zoom = 1;
        self.left = 0;
        self.music_len = 0.;
        self.music_pending = false;
        self.ready = false;
        self.rendered = None;
        self.menu = None;
        self.detail_frame = None;
        self.detail_due = None;
        self.magnification = 1.;
        self.wheel_at = None;
        self.strip_busy = false;
        self.strip_id += 1;
        self.strip_due = None;
        self.pending = false;
        self.loading = i < self.items.len();
        self.selected = self.loading.then_some(i);
        self.request_cover(i);
        self.markers = Default::default();
        self.clip = None;
        self.strip = (0..12).map(|_| Pixels::new()).collect();
        self.frame = 0;
        self.edit = Edit::new(1);
        self.lut = None;
        self.before = false;
        self.undo.clear();
        self.redo.clear();
        if !self.loading {
            self.strip.clear();
            return;
        }
        self.status = "Reading lens calibration and motion data…".into();
        let tx = self.tx.clone();
        let id = self.generation;
        let path = self.items[i].path.clone();
        thread::spawn(move || {
            let _ = tx.send(Event::Loaded(id, Clip::load(&path)));
        });
    }
    fn apply(&mut self, event: Event) {
        match event {
            Event::Music(id, path, start, result) if id == self.generation => {
                self.music_pending = false;
                match result {
                    Ok(len) => {
                        if let Some(start) = start {
                            self.music_len = len;
                            self.begin();
                            self.edit.sound = crate::edit::Sound {
                                track: Some(path),
                                start,
                                original: self.edit.sound.original,
                                duration: len,
                                ..Default::default()
                            };
                            self.audio_changed();
                        } else if self.edit.sound.track.as_ref() == Some(&path) {
                            self.music_len = len;
                        }
                    }
                    Err(e) => self.status = format!("Music unavailable: {e}"),
                }
            }
            Event::Board(id, old, result) => {
                let canceled = self
                    .job
                    .take()
                    .is_some_and(|j| j.cancel.load(Ordering::Relaxed));
                if id != self.generation {
                    return;
                }
                if canceled {
                    self.status = "Board analysis canceled".into();
                    return;
                }
                match result {
                    Ok(edit) if *old == self.edit => {
                        let n = edit.keys.len();
                        self.apply_pov(|e| *e = *edit);
                        self.fit_keys();
                        self.load_strip();
                        self.status = format!("Board POV · {n} editable tilt keys");
                    }
                    Ok(_) => self.status = "Edit changed during board analysis".into(),
                    Err(err) => self.status = err.to_string(),
                }
            }
            Event::ShotTrack(old, index, tool, result) => {
                let canceled = self
                    .job
                    .take()
                    .is_some_and(|j| j.cancel.load(Ordering::Relaxed));
                if !self.studio.active || !Arc::ptr_eq(&self.studio.doc, &old) {
                    self.studio.message = "Timeline changed · Tracking result discarded".into();
                } else if canceled {
                    self.studio.message = "Tracking canceled".into();
                } else {
                    match result.and_then(|t| self.studio.finish_track(*t, index, tool)) {
                        Ok(()) => self.show_box = true,
                        Err(e) => self.studio.message = e.to_string(),
                    }
                }
            }
            Event::Tracking(id, old, tool, result) => {
                if self
                    .job
                    .take()
                    .is_some_and(|j| j.cancel.load(Ordering::Relaxed))
                {
                    self.status = "Tracking canceled".into();
                    return;
                }
                if id != self.generation {
                    return;
                }
                match result {
                    Ok(t) if *old == self.edit => {
                        let n = t.end - t.start;
                        let partial = t.start != old.start || t.end != old.end;
                        self.show_box = true;
                        let mut updated = (*old).clone();
                        if let Err(err) = tool.install(&mut updated, t) {
                            self.status = err.to_string();
                            return;
                        }
                        self.change(|e| *e = updated);
                        if tool != crate::track::Tool::Replace {
                            self.status = format!("{} · Updated subject path", tool.name());
                            return;
                        }
                        self.status = format!(
                            "Tracked {:.1} s · {}",
                            n as f32 / self.fps(),
                            if partial {
                                "Lost subject outside the highlighted range"
                            } else {
                                "Drag the blue handles to trim tracking"
                            }
                        );
                    }
                    Ok(_) => {
                        self.status = "Edit changed during tracking. Track again to apply.".into()
                    }
                    Err(err) => self.status = err.to_string(),
                }
            }
            Event::Loaded(id, result) if id == self.generation => {
                self.loading = false;
                match result {
                    Ok(c) => {
                        self.status.clear();
                        self.items[self.selected.unwrap()].bad = false;
                        match read_edit(self.project.as_deref(), &c.path, c.frames) {
                            Ok(e) => {
                                self.edit = e;
                                match self.edit.lut.as_deref().map(Lut::read).transpose() {
                                    Ok(lut) => self.lut = lut,
                                    Err(err) => {
                                        self.status = format!(
                                            "Missing LUT · relink or turn it off in Color · {err}"
                                        )
                                    }
                                }
                            }
                            Err(err) => {
                                self.status = format!("Edit restore failed: {err}");
                                self.edit = Edit::new(c.frames)
                            }
                        }
                        if let Some(p) = self.edit.sound.track.clone() {
                            self.probe_music(p, None)
                        }
                        self.frame = self.edit.start;
                        self.clip = Some(c);
                        self.fit_keys();
                        self.refresh();
                        self.load_strip();
                    }
                    Err(e) => {
                        self.items[self.selected.unwrap()].bad = true;
                        self.status = e.to_string()
                    }
                }
            }
            Event::Cover(path, image) => {
                self.covers = self.covers.saturating_sub(1);
                if let (Ok(data), Some(item)) = (image, self.items.iter().find(|v| v.path == path))
                {
                    item.cover.set(160, 80, data);
                }
            }
            Event::StripDone(id) if id == self.strip_id => self.strip_busy = false,
            Event::Tile(id, i, pix) if id == self.strip_id => {
                self.strip[i].set(160, 90, pix);
            }
            Event::Draw(id, seq, detail, proxy, result) if id == self.generation => {
                if seq != self.seq && proxy != (self.proxy || self.scrub_at.is_some()) {
                    return;
                }
                if detail && (self.playing.is_some() || (seq != self.seq && self.live.is_none())) {
                    return;
                }
                if seq == self.seq {
                    self.pending = false
                } else if self.playing.is_none() && self.live.is_none() {
                    return;
                }
                match result {
                    Ok(((w, h), pix)) => {
                        self.rendered = Some((w, h));
                        self.detail_frame = detail.then_some(self.frame);
                        if self.playing.is_none() || self.tab == 1 {
                            self.histogram.set(240, 64, histogram(&pix));
                        }
                        self.monitor.set(w as u32, h as u32, pix);
                        self.ready = true;
                    }
                    Err(e) if detail => {
                        self.status = format!("Full detail unavailable · {e}");
                        self.detail_frame = None;
                    }
                    Err(e) if seq == self.seq => {
                        self.pause();
                        self.status = e.to_string()
                    }
                    _ => {}
                }
            }
            Event::Progress(n) => {
                if let Some(j) = &mut self.job {
                    j.done = n
                }
            }
            Event::Done(result) => {
                if self.studio.active {
                    self.studio.message = match &result {
                        Ok(p) => format!(
                            "Saved {}",
                            p.file_name().unwrap_or_default().to_string_lossy()
                        ),
                        Err(e) => format!("{e:#}"),
                    };
                }
                self.job = None;
                self.status = match result {
                    Ok(path) => format!("Exported {}", path.display()),
                    Err(e) => format!("{e:#}"),
                };
            }
            _ => {}
        }
    }
    pub fn hover_effect(&mut self, kind: rosmo::effects::Kind, inside: bool) {
        if inside && !self.fx_open || !inside && self.fx_hover != Some(kind) {
            return;
        }
        let preview = inside.then_some(kind);
        let st = &mut self.studio;
        if st.active {
            if st.playing.is_some() || st.selecting || st.live.is_some() {
                self.fx_hover = None;
                return;
            }
            st.preview_effect(preview);
            self.fx_hover = preview;
        } else if self.playing.is_none() && self.live.is_none() {
            self.fx_hover = preview;
            if inside {
                self.detail_due = None;
                self.request_frame(false);
            } else {
                self.refresh();
            }
        }
    }
    pub fn refresh(&mut self) {
        self.fx_hover = None;
        if !self.armed {
            self.search = None;
        }
        let stationary = self.hq && self.playing.is_none();
        let detail = stationary
            && self.scrub_at.is_none()
            && (self.detail_frame == Some(self.frame) || self.headless);
        self.detail_due = (stationary && self.scrub_at.is_none() && !detail && self.live.is_none())
            .then(Instant::now);
        self.request_frame(detail)
    }
    fn request_frame(&mut self, detail: bool) {
        if let Some(c) = self.clip.clone() {
            self.seq += 1;
            let mut edit = self.edit.clone();
            if let Some(d) = self.curve_drag
                && d.shot.is_none()
            {
                let _ = edit.connect(d.first, crate::edit::Curve::Custom(d.points));
            }
            if let Some(kind) = self.fx_hover {
                edit.audition(kind, self.frame, c.frames);
            }
            if let Some(cam) = self.live {
                edit.camera = edit.with_bank(&c.rig, self.frame, cam);
                edit.bank = 0.;
                edit.clear_subjects();
                edit.clear_keys()
            }
            if self.armed
                && let Some(view) = self.search
            {
                let _ = crate::track::scout(&mut edit, view);
            }
            if self.before {
                edit.color = Default::default();
                edit.tone = [0.; 5];
                edit.grade = [0.; 7];
                edit.lut = None;
            }
            // Switching resolution keeps the original decoder and optical
            // flow alive. Large timeline jumps use a separate LRF reader.
            let proxy = (self.proxy || self.scrub_at.is_some()) && !detail;
            let channel = if proxy { &self.proxy_draw } else { &self.draw };
            self.pending = channel
                .send(Request {
                    hq: detail,
                    proxy,
                    generation: self.generation,
                    seq: self.seq,
                    frame: self.frame,
                    clip: c,
                    edit,
                    lut: if self.before { None } else { self.lut.clone() },
                })
                .is_ok();
            // A virtual Rune clock can advance many seconds before a real decoder
            // completes one seek. Serialize updates for deterministic CLI snapshots.
            if self.headless {
                while self.pending {
                    match self.rx.recv_timeout(Duration::from_secs(10)) {
                        Ok(event) => self.apply(event),
                        Err(_) => break,
                    }
                }
            }
        }
    }
    fn fit_keys(&mut self) {
        if self.edit.keys.len() < 12 || !(self.edit.start..self.edit.end).contains(&self.frame) {
            return;
        }
        let len = self.edit.end - self.edit.start;
        let target = (len + len / 10).max(20);
        self.zoom = (self.frames() / target).clamp(1, 128);
        self.left = self
            .edit
            .start
            .saturating_sub((self.span() - len) / 2)
            .min(self.frames() - self.span());
    }

    fn load_strip(&mut self) {
        let Some(c) = self.clip.clone() else { return };
        self.strip_busy = true;
        self.strip_due = None;
        self.strip_window = (self.left, self.span());
        self.strip_id += 1;
        let id = self.strip_id;
        self.stop_strip.store(true, Ordering::Relaxed);
        self.stop_strip = Arc::default();
        let stop = self.stop_strip.clone();
        let tx = self.tx.clone();
        let (left, span) = self.strip_window;
        let camera = self.edit.at(self.frame);
        let curvature = self.edit.curvature;
        let action_lens = self.edit.action_lens;
        let bank = self.edit.bank;
        let level = self.edit.level;
        thread::spawn(move || {
            // Lightweight, ungraded reference at the current camera angle.
            let mut view = Edit::new(c.frames);
            view.camera = camera;
            view.level = level;
            view.curvature = curvature;
            view.action_lens = action_lens;
            view.bank = bank;
            view.flow = false;
            media::filmstrip_window(&c, &view, left..left + span, |i, pix| {
                !stop.load(Ordering::Relaxed) && tx.send(Event::Tile(id, i, pix)).is_ok()
            });
            let _ = tx.send(Event::StripDone(id));
        });
    }

    fn busy(&self) -> bool {
        self.scrub_at.is_some()
            || self.detail_due.is_some()
            || self.music_pending
            || self.sound_due.is_some()
            || self.pending
            || self.loading
            || self.covers > 0
            || self.strip_due.is_some()
            || self.strip_busy
            || self.job.is_some()
    }
    pub fn poll(&mut self, _: f64, tx: &mut Tx) -> bool {
        let mut changed = self.studio.poll(tx);
        while let Ok(event) = self.rx.try_recv() {
            self.apply(event);
            changed = true
        }
        if let (Some((at, start)), Some(c)) = (self.playing, &self.clip) {
            let f = start + (at.elapsed().as_secs_f64() * c.fps) as usize;
            if let Some((end, back)) = self.audition
                && f >= end
            {
                self.seek(back);
                changed = true;
            } else if f >= self.edit.end {
                self.pause();
                self.frame = self.edit.end - 1;
                self.refresh();
                changed = true
            } else if f != self.frame {
                self.frame = f;
                self.refresh();
                changed = true
            }
        }
        if self
            .scrub_at
            .is_some_and(|t| t.elapsed() >= Duration::from_millis(85))
        {
            self.scrub_at = None;
            self.refresh()
        }
        if self.detail_due.is_some_and(|t| {
            t.elapsed() >= Duration::from_millis(if self.proxy { 180 } else { 65 })
        }) && !self.pending
        {
            self.detail_due = None;
            if self.hq && self.playing.is_none() && self.live.is_none() {
                self.request_frame(true)
            }
        }
        if self.playing.is_some() && self.frame >= self.left + self.span() {
            self.left = self.frame.min(self.frames() - self.span())
        }
        // Coalesce horizontal drags and wheel zooms before opening decoders.
        if self.clip.is_some() {
            let window = (self.left, self.span());
            if self.strip_window == window {
                self.strip_due = None;
            } else if let Some((pending, since)) = self.strip_due
                && pending == window
            {
                if since.elapsed() >= Duration::from_millis(130) {
                    self.load_strip();
                    changed = true;
                }
            } else {
                self.strip_due = Some((window, Instant::now()));
            }
        }
        if self
            .sound_due
            .is_some_and(|t| t.elapsed().as_millis() > 150)
        {
            self.sound_due = None;
            self.sync_audio();
            changed = true;
        }
        if self.dirty.is_some_and(|t| t.elapsed().as_millis() > 350) {
            self.flush();
            changed = true
        }
        if self.busy() || self.playing.is_some() || self.dirty.is_some() {
            tx.wake_after(Duration::from_millis(
                if self.pending || self.playing.is_some() {
                    6
                } else {
                    55
                },
            ))
        }
        changed
    }
    fn flush(&mut self) {
        if self.dirty.take().is_some()
            && !self.headless
            && let Some(c) = &self.clip
            && let Err(e) = save(self.project.as_deref(), &c.path, &self.edit)
        {
            self.dirty = Some(Instant::now());
            self.status = format!("Could not save edit: {e}");
        }
    }
    pub fn preview_move(&mut self, first: usize, last: usize) {
        let back = self.frame;
        self.seek(first);
        self.toggle();
        if self.playing.is_some() {
            self.audition = Some((last + 1, back));
        }
    }
    pub fn pause(&mut self) {
        self.audition = None;
        self.playing = None;
        self.scrub_at = None;
        self.audio.clear();
        self.sound_due = None
    }
    pub fn toggle(&mut self) {
        if self.playing.is_some() {
            self.pause();
            self.refresh();
            return;
        }
        if self.clip.is_none() {
            return;
        }
        self.armed = false;
        self.selection = None;
        self.detail_due = None;
        if self.frame < self.edit.start || self.frame >= self.edit.end - 1 {
            self.frame = self.edit.start;
            self.left = self.frame.min(self.frames() - self.span());
            self.refresh();
        }
        self.playing = Some((Instant::now(), self.frame));
        self.refresh();
        self.sync_audio();
    }
    fn sync_audio(&mut self) {
        self.audio.clear();
        if !self.muted
            && !self.headless
            && self.playing.is_some()
            && self.frame < self.edit.end
            && let Some(c) = &self.clip
        {
            match crate::audio::monitor(c, &self.edit, self.frame) {
                Ok(v) => self.audio = v,
                Err(e) => self.status = format!("Audio: {e}"),
            }
        }
    }
    pub fn fps(&self) -> f32 {
        self.clip.as_ref().map_or(30., |c| c.fps as f32)
    }
    pub fn span(&self) -> usize {
        self.frames().div_ceil(self.zoom)
    }
    pub fn scale_time(&mut self, inward: bool) {
        self.zoom = if inward {
            (self.zoom * 2).min(128).min((self.frames() / 20).max(1))
        } else {
            (self.zoom / 2).max(1)
        };
        self.left = self
            .frame
            .saturating_sub(self.span() / 2)
            .min(self.frames() - self.span());
    }
    pub fn audio_changed(&mut self) {
        self.dirty = Some(Instant::now());
        self.sound_due = Some(Instant::now())
    }
    pub fn music(&mut self, path: PathBuf) {
        self.probe_music(path, Some(self.frame as f32 / self.fps()))
    }
    fn probe_music(&mut self, path: PathBuf, start: Option<f32>) {
        if self.music_pending {
            return;
        }
        self.music_pending = true;
        let id = self.generation;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = crate::audio::duration(&path);
            let _ = tx.send(Event::Music(id, path, start, result));
        });
    }
    pub fn trim_track(&mut self, left: bool, frame: usize) {
        self.change(|e| {
            if let Some(i) = e.nearest(frame) {
                e.trim_subject(i, left, frame + usize::from(!left));
            }
        })
    }
    pub fn arm(&mut self) {
        if self.job.is_some() {
            return;
        }
        self.selection = None;
        self.track_tool = Default::default();
        self.armed = !self.armed;
        if self.search.take().is_some() {
            self.refresh();
        }
        if self.armed {
            self.pause();
            if !(self.edit.start..self.edit.end).contains(&self.frame) {
                self.seek(self.edit.start)
            }
            self.track_tool =
                crate::track::Tool::at(&self.edit, self.edit.start..self.edit.end, self.frame);
            self.tab = 0;
        }
    }
    fn load_view(&mut self, path: &Path, motion: bool) -> Result<()> {
        let c = self.clip.as_deref().context("Select an Osmo clip")?;
        let edit = rosmo::view::View::load(path, c, &self.edit, motion)?;
        self.apply_pov(|e| *e = edit);
        self.fit_keys();
        self.load_strip();
        Ok(())
    }
    pub fn load_angle(&mut self, path: &Path) -> Result<()> {
        self.load_view(path, false)
    }
    pub fn load_path(&mut self, path: &Path) -> Result<()> {
        self.load_view(path, true)
    }
    pub fn fix_view(&mut self) {
        let f = self.frame;
        let radius = (self.fps() * 2.).round().max(1.) as usize;
        match rosmo::view::correction(&self.edit, self.frames(), f, radius, self.edit.at(f)) {
            Ok(edit) => {
                self.change(|e| *e = edit);
                self.status =
                    "Adjust the center key · Drag the outer keys to change the return time".into();
                // Keep the three handles accessible on a long ride.
                self.zoom = (self.frames() / (radius * 4)).clamp(1, 128);
                self.left = f
                    .saturating_sub(self.span() / 2)
                    .min(self.frames() - self.span());
            }
            Err(e) => self.status = e.to_string(),
        }
    }
    pub fn camera_move(&mut self, kind: rosmo::sequence::CameraMove) {
        let mut e = self.edit.clone();
        let (first, last) = (e.start, e.end - 1);
        match kind.apply(&mut e, first, last) {
            Ok(()) => {
                self.apply_pov(|edit| *edit = e);
                self.fit_keys();
                self.status = "Camera move applied · Drag keys to retime".into();
            }
            Err(err) => self.status = err.to_string(),
        }
    }
    pub fn apply_pov(&mut self, update: impl FnOnce(&mut Edit)) {
        self.armed = false;
        self.selection = None;
        self.magnification = 1.;
        self.change(update);
    }
    pub fn follow_board(&mut self) {
        let Some(c) = self.clip.clone() else {
            return;
        };
        if self.job.is_some() {
            return;
        }
        let old = self.edit.clone();
        let id = self.generation;
        let tx = self.tx.clone();
        let stop = Arc::<AtomicBool>::default();
        self.job = Some(Job {
            started: Instant::now(),
            done: 0,
            total: old.end - old.start,
            cancel: stop.clone(),
            still: false,
        });
        self.status = "Analyzing board over trim…".into();
        thread::spawn(move || {
            let result = rosmo::pov::board(&c, &old, 0.71, |i| {
                !stop.load(Ordering::Relaxed) && tx.send(Event::Progress(i)).is_ok()
            });
            let _ = tx.send(Event::Board(id, Box::new(old), result.map(Box::new)));
        });
    }
    pub fn track(&mut self, selection: [f32; 4]) {
        self.selection = None;
        self.armed = false;
        let search = self.search.take();
        if search.is_some() {
            self.refresh();
        }
        let Some(c) = self.clip.clone() else { return };
        if self.job.is_some() {
            return;
        }
        let start = self.frame;
        let old = self.edit.clone();
        let tool = self.track_tool;
        let range = match tool.range(&old, old.start..old.end, start) {
            Ok(r) => r,
            Err(e) => {
                self.status = e.to_string();
                return;
            }
        };
        let id = self.generation;
        let tx = self.tx.clone();
        let stop = Arc::<AtomicBool>::default();
        self.job = Some(Job {
            started: Instant::now(),
            done: 0,
            total: if matches!(tool, crate::track::Tool::Pin(_)) {
                1
            } else {
                range.len()
            },
            cancel: stop.clone(),
            still: false,
        });
        let model = self.model.clone().filter(|_| self.assisted);
        self.status = if matches!(tool, crate::track::Tool::Pin(_)) {
            "Adjusting subject…"
        } else if model.is_some() {
            "AI tracking locally…"
        } else {
            "Tracking subject…"
        }
        .into();
        thread::spawn(move || {
            let result = tool.run(
                &c,
                &old,
                old.start..old.end,
                start,
                crate::track::Selection {
                    bounds: selection,
                    search,
                    model,
                },
                |i| {
                    !stop.load(Ordering::Relaxed)
                        && (!i.is_multiple_of(4) || tx.send(Event::Progress(i)).is_ok())
                },
            );
            let _ = tx.send(Event::Tracking(id, Box::new(old), tool, result));
        });
        if self.headless {
            while self.job.is_some() {
                match self.rx.recv_timeout(Duration::from_secs(30)) {
                    Ok(event) => self.apply(event),
                    Err(_) => break,
                }
            }
        }
    }
    pub fn social(&mut self, guide: u8) {
        self.guides = guide;
        self.focus = true;
        self.armed = false;
        self.selection = None;
        self.magnification = 1.;
        self.change(Edit::portrait);
        self.status = "9:16 · 1080 × 1920 · H.264 · Guides are preview only".into()
    }
    pub fn wheel_zoom(&mut self, delta: f32) {
        if self.armed || self.menu.is_some() || self.live.is_some() || delta == 0. {
            return;
        }
        let scale = delta.clamp(-0.5, 0.5).exp();
        if self.edit.format == 3 {
            self.magnification = (self.magnification * scale).clamp(1., 5.);
            return;
        }
        let mut cam = self.edit.at(self.frame);
        let fov = (cam[3] / scale).clamp(35., 175.);
        if cam[3] == fov {
            return;
        }
        if self.wheel_at.is_none_or(|t| t.elapsed().as_millis() > 320) {
            self.begin()
        }
        self.wheel_at = Some(Instant::now());
        cam[3] = fov;
        self.edit.set_camera(self.frame, cam, false);
        self.changed()
    }
    pub fn camera_drag(&mut self, cam: [f32; 4], done: bool) {
        if done {
            self.live = None;
            self.edit.set_camera(self.frame, cam, false);
            self.changed()
        } else {
            self.live = Some(cam);
            self.refresh()
        }
    }
    pub fn scrub(&mut self, f: usize) {
        self.audition = None;
        if !self.proxy
            && self.clip.as_ref().is_some_and(|c| c.proxy.is_some())
            && (self.scrub_at.is_some() || f.abs_diff(self.frame) > 3)
        {
            self.scrub_at = Some(Instant::now());
            self.detail_frame = None;
        }
        self.frame = f.min(self.frames() - 1);
        if self.playing.is_some() {
            self.playing = Some((Instant::now(), self.frame));
            self.audio.clear();
            self.sound_due = Some(Instant::now());
        }
        self.refresh()
    }
    pub fn mute(&mut self) {
        self.muted = !self.muted;
        self.sync_audio();
    }
    pub fn seek(&mut self, f: usize) {
        self.menu = None;
        self.pause();
        self.frame = f.min(self.frames() - 1);
        if self.frame < self.left || self.frame >= self.left + self.span() {
            self.left = self
                .frame
                .saturating_sub(self.span() / 2)
                .min(self.frames() - self.span())
        }
        self.refresh()
    }
    pub fn frames(&self) -> usize {
        self.clip.as_ref().map_or(1, |c| c.frames)
    }
    pub fn begin(&mut self) {
        self.wheel_at = None;
        if self.undo.len() > 80 {
            self.undo.remove(0);
        }
        self.undo.push((self.edit.clone(), self.lut.clone()));
        self.redo.clear();
    }
    pub fn changed(&mut self) {
        self.markers.review = None;
        self.before = false;
        self.dirty = Some(Instant::now());
        self.refresh()
    }
    pub fn change(&mut self, update: impl FnOnce(&mut Edit)) {
        self.begin();
        update(&mut self.edit);
        self.changed()
    }
    pub fn restore(&mut self, redo: bool) {
        self.wheel_at = None;
        let (src, dest) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some((e, lut)) = src.pop() {
            dest.push((self.edit.clone(), self.lut.clone()));
            if self.edit.sound.track != e.sound.track {
                self.music_len = 0.;
                if let Some(path) = e.sound.track.clone() {
                    self.probe_music(path, None)
                }
            }
            self.edit = e;
            self.lut = lut;
            self.sound_due = Some(Instant::now());
            self.changed()
        }
    }
    pub fn load_look(&mut self, path: &Path) -> Result<()> {
        let mut e = self.edit.clone();
        let lut = crate::extensions::apply_look(path, &mut e, &crate::extensions::data_dir())?;
        self.begin();
        self.edit = e;
        self.lut = lut;
        self.changed();
        Ok(())
    }
    pub fn import_track(&mut self, path: &Path) -> Result<()> {
        let c = self.clip.as_deref().context("Select a clip")?;
        let t = rosmo::project::load_track(path, c, self.edit.level)?;
        self.change(|e| {
            e.clear_subjects();
            e.tracking = Some(t)
        });
        self.show_box = true;
        Ok(())
    }
    pub fn load_project(&mut self, path: &Path) -> Result<()> {
        let c = self.clip.as_deref().context("Select a clip")?;
        let doc = rosmo::project::Project::open(path)?;
        anyhow::ensure!(
            doc.source == c.path && doc.frames == c.frames,
            "Select the project's source clip first"
        );
        let lut = doc.lut()?;
        self.pause();
        self.begin();
        self.markers = Default::default();
        self.edit = doc.edit;
        self.lut = lut;
        self.music_len = 0.;
        if let Some(p) = self.edit.sound.track.clone() {
            self.probe_music(p, None)
        }
        self.armed = false;
        self.selection = None;
        self.magnification = 1.;
        self.frame = self.edit.start;
        self.left = 0;
        self.zoom = 1;
        self.fit_keys();
        self.load_strip();
        self.show_box = self.edit.tracking.is_some();
        self.changed();
        Ok(())
    }
    pub fn load_lut(&mut self, path: Option<PathBuf>) {
        match path.as_deref().map(Lut::read).transpose() {
            Ok(lut) => {
                self.begin();
                self.lut = lut;
                self.edit.lut = path;
                self.changed()
            }
            Err(e) => self.status = format!("Cannot open LUT: {e}"),
        }
    }
    pub fn keyframe(&mut self) {
        let f = self.frame;
        self.change(|e| e.toggle_key(f))
    }
    pub fn trim(&mut self, start: bool) {
        let f = self.frame;
        self.change(|e| {
            if start {
                e.start = f;
                e.end = e.end.max(f + 1)
            } else {
                e.end = f + 1;
                e.start = e.start.min(f)
            }
        })
    }
    pub fn still(&mut self, path: PathBuf) {
        if self.job.is_some() {
            return;
        }
        let Some(c) = self.clip.clone() else { return };
        if self.edit.lut.is_some() && self.lut.is_none() {
            self.status = "Choose or disable the missing LUT before saving".into();
            return;
        }
        let e = self.edit.clone();
        let frame = self.frame;
        let lut = self.lut.clone();
        let tx = self.tx.clone();
        self.status = "Saving 16-bit PNG…".into();
        self.job = Some(Job {
            started: Instant::now(),
            still: true,
            done: 0,
            total: 1,
            cancel: Arc::default(),
        });
        thread::spawn(move || {
            let result = media::snapshot(&c, &e, lut.as_deref(), frame, &path);
            let _ = tx.send(Event::Done(result.map(|_| path)));
        });
    }
    pub fn export(&mut self, path: PathBuf) {
        if self.job.is_some() {
            return;
        }
        self.pause();
        let Some(c) = self.clip.clone() else { return };
        let edit = self.edit.clone();
        let lut = self.lut.clone();
        let tx = self.tx.clone();
        let cancel = Arc::<AtomicBool>::default();
        let stop = cancel.clone();
        self.job = Some(Job {
            started: Instant::now(),
            still: false,
            done: 0,
            total: edit.end - edit.start,
            cancel,
        });
        self.status.clear();
        thread::spawn(move || {
            let result = media::export(&c, &edit, lut.as_deref(), &path, |n| {
                !stop.load(Ordering::Relaxed) && tx.send(Event::Progress(n)).is_ok()
            });
            let _ = tx.send(Event::Done(result.map(|_| path)));
        });
    }
    pub fn key(&mut self, k: &KeyEvent, _: &mut Tx) -> bool {
        use rosmo::sequence::Change;
        if k.key == Key::Function(1) || k.is_command('/') {
            crate::ui::guide::open(self, 0);
            return true;
        }
        if self.guide.is_some() {
            if k.key == Key::Escape {
                self.guide = None;
                return true;
            }
            return false;
        }
        if self.projects {
            if k.key == Key::Escape && self.project.is_some() {
                self.projects = false;
                return true;
            }
            return false;
        }
        let multi = self.studio.active;
        if !multi && self.clip.is_none() {
            return false;
        }
        if multi && k.key == Key::Escape && self.studio.captions.take().is_some() {
            return true;
        }
        if k.key == Key::Escape && self.markers.open {
            self.markers = Default::default();
            return true;
        }
        if crate::ui::keys::shortcut(self, k) {
            return true;
        }
        if k.is_command('z') {
            self.key_panel.clear();
            self.markers = Default::default();
            if multi {
                self.studio.restore(k.mods.shift)
            } else {
                self.restore(k.mods.shift)
            }
            return true;
        }
        if multi && k.is_command('h') && k.mods.shift {
            self.studio.toggle_history();
            return true;
        }
        if multi && k.key == Key::Escape && self.studio.selecting {
            self.studio.cancel_selection();
            return true;
        }
        if multi && k.key == Key::Escape && self.studio.history.take().is_some() {
            return true;
        }
        if k.is_command('g') && multi && self.studio.index > 0 {
            let index = self.studio.index;
            self.studio.change(Change::CopyColor {
                index,
                from: index - 1,
            });
            return true;
        }
        if k.is_command('d') && multi && !self.studio.doc.clips.is_empty() {
            self.studio.change(Change::Duplicate {
                index: self.studio.index,
            });
            return true;
        }
        if let Some(i) = ['1', '2', '3', '4']
            .iter()
            .position(|&n| k.is_command(n))
            .or_else(|| k.is_command('e').then_some(3))
        {
            self.markers = Default::default();
            if multi {
                self.studio.history = None;
                self.studio.tab = [0, 3, 1, 2][i]
            } else {
                self.tab = [0, 1, 3, 2][i]
            }
            return true;
        }
        if k.mods.cmd || k.mods.alt || k.mods.ctrl || k.mods.logo {
            return false;
        }
        if matches!(k.key, Key::Left | Key::Right | Key::Home | Key::End) {
            let (frame, start, end, fps) = if multi {
                (
                    self.studio.frame,
                    0,
                    self.studio.doc.total(),
                    self.studio.doc.fps,
                )
            } else {
                (
                    self.frame,
                    self.edit.start,
                    self.edit.end,
                    self.fps() as f64,
                )
            };
            let n = if k.mods.shift {
                fps.round().max(1.) as usize
            } else {
                1
            };
            let f = match k.key {
                Key::Home => start,
                Key::End => end.saturating_sub(1),
                Key::Left => frame.saturating_sub(n),
                _ => frame.saturating_add(n),
            };
            if multi {
                self.studio.seek(f)
            } else {
                self.seek(f)
            }
            return true;
        }
        let text = if let Key::Text(t) = &k.key {
            t.to_ascii_lowercase()
        } else {
            String::new()
        };
        match text.as_str() {
            "c" if multi && !k.mods.shift => {
                crate::ui::captions::toggle(self);
                return true;
            }
            "p" if k.mods.shift => {
                crate::ui::markers::toggle(self);
                return true;
            }
            "p" => {
                crate::ui::markers::add(self);
                return true;
            }
            "," | "." => {
                crate::ui::markers::jump(self, text == ".");
                return true;
            }
            _ => {}
        }
        if matches!(text.as_str(), "=" | "+" | "-" | "0") {
            let more = matches!(text.as_str(), "=" | "+");
            if multi {
                if text == "0" {
                    self.studio.zoom = 1;
                }
                self.studio.scale(more);
            } else {
                if text == "0" {
                    self.zoom = 1;
                }
                self.scale_time(more);
            }
            return true;
        }
        if (self.markers.open || multi && self.studio.captions.is_some())
            && matches!(k.key, Key::Delete | Key::Backspace)
        {
            // Never delete a video shot from inside the marker inspector.
            return true;
        }
        if multi {
            let st = &mut self.studio;
            match (&k.key, text.as_str()) {
                (Key::Escape, _) => self.workspace(false),
                (Key::Up | Key::Down, _) => st.jump_shot(k.key == Key::Down),
                (Key::Delete | Key::Backspace, _) if !st.doc.clips.is_empty() => {
                    st.change(Change::Remove { index: st.index })
                }
                (_, " ") => st.toggle(),
                (_, "s") => st.split(),
                (_, "m") => st.mute(),
                (_, "k" | "f") => st.camera_key(text == "f"),
                (_, "[" | "]") => st.jump_key(text == "]"),
                _ => return false,
            }
            return true;
        }
        match (&k.key, text.as_str()) {
            (_, " ") => self.toggle(),
            (_, "k") => self.keyframe(),
            (_, "i" | "o") => self.trim(text == "i"),
            (_, "m") => self.mute(),
            (_, "b") => {
                self.before = !self.before;
                self.refresh();
            }
            (_, "t") => self.arm(),
            (_, "f") => self.fix_view(),
            (_, "[" | "]") => {
                let keys = &self.edit.keys;
                let next = if text == "]" {
                    keys.get(keys.partition_point(|k| k.0 <= self.frame))
                } else {
                    keys.partition_point(|k| k.0 < self.frame)
                        .checked_sub(1)
                        .map(|i| &keys[i])
                };
                if let Some((f, _)) = next {
                    self.seek(*f);
                }
            }
            (Key::Escape, _) => {
                self.menu = None;
                self.armed = false;
                self.selection = None;
                self.live = None;
                self.refresh()
            }
            _ => return false,
        }
        true
    }
}

fn histogram(rgba: &[u8]) -> Vec<u8> {
    let mut bins = [[0u32; 3]; 240];
    for px in rgba
        .as_chunks::<4>()
        .0
        .iter()
        .step_by((rgba.len() / 400_000).max(1) | 1)
    {
        for i in 0..3 {
            bins[px[i] as usize * 240 / 256][i] += 1
        }
    }
    let max = bins.iter().flatten().max().copied().unwrap_or(1).max(1) as f32;
    let mut out = vec![];
    for row in (0..64).rev() {
        for (x, bin) in bins.iter().enumerate() {
            let mut p = [23, 26, 33, 255];
            if x % 60 == 0 || row % 16 == 0 {
                p = [40, 43, 50, 255]
            }
            for i in 0..3 {
                if (bin[i] as f32 / max).sqrt() * 63. > row as f32 {
                    p[i] = [235, 210, 251][i]
                }
            }
            out.extend(p)
        }
    }
    out
}

#[test]
fn playback_survives_camera_drag() {
    let mut s = State::init();
    s.headless = true;
    s.edit = Edit::new(100);
    s.playing = Some((Instant::now(), 0));
    s.keyframe();
    s.begin();
    let mut cam = s.edit.camera;
    for frame in 1..=30 {
        s.frame = frame;
        cam[0] += 1.;
        s.camera_drag(cam, frame == 30);
        assert!(s.playing.is_some());
        assert_eq!(s.edit.keys.len(), if frame == 30 { 2 } else { 1 });
    }
    assert!(s.live.is_none());
    assert_eq!(s.edit.keys[1], (30, cam));
    s.restore(false);
    assert_eq!(s.edit.keys.len(), 1);
    s.pause();
    s.begin();
    s.camera_drag(cam, true);
    assert!(s.playing.is_none());
}
#[test]
fn zoom_undo_and_panorama_inspection() {
    let mut s = State::init();
    let old = s.edit.camera;
    s.wheel_zoom(0.1);
    s.wheel_zoom(0.2);
    assert!(s.edit.camera[3] < old[3]);
    s.restore(false);
    assert_eq!(s.edit.camera, old);
    s.edit.format = 3;
    s.wheel_zoom(0.1);
    assert!(s.magnification > 1.);
    assert_eq!(s.edit.camera, old);
}
#[test]
#[ignore = "Set ROSMO_TEST_CLIP to 0055"]
fn preview_pipeline() -> Result<()> {
    let c = Clip::load(Path::new(&std::env::var_os("ROSMO_TEST_CLIP").unwrap()))?;
    let (input, requests) = mpsc::channel();
    let (out, events) = mpsc::channel();
    let render_thread = thread::spawn(move || worker(requests, out));
    let draw = |hq: bool, frame: usize| -> Result<_> {
        let mut e = Edit::new(c.frames);
        e.color.profile = 1;
        e.grade[0] = 0.15;
        e.color.shoulder = 25.;
        e.color.bands[4][1] = -12.;
        input
            .send(Request {
                hq,
                proxy: false,
                frame,
                edit: e,
                clip: c.clone(),
                seq: frame,
                generation: 1,
                lut: None,
            })
            .unwrap();
        let Event::Draw(_, _, _, _, result) = events.recv()? else {
            unreachable!()
        };
        result
    };
    assert_eq!(draw(false, 0)?.0, (2560, 1440));
    let start = Instant::now();
    for f in 1..89 {
        draw(false, f)?;
    }
    let previous = draw(false, 89)?.1;
    draw(false, 90)?;
    println!(
        "1440p original preview worker {:.2} frames/s",
        90. / start.elapsed().as_secs_f64()
    );
    let start = Instant::now();
    let hq = draw(true, 90)?;
    assert_eq!(hq.0, (3840, 2160));
    let first = start.elapsed();
    let start = Instant::now();
    assert_eq!(hq.1, draw(true, 90)?.1);
    println!(
        "Source refresh {first:?}, cached redraw {:?}",
        start.elapsed()
    );
    let start = Instant::now();
    let reverse = draw(false, 89)?.1;
    println!("Backstep {:?}", start.elapsed());
    if std::env::var_os("ROSMO_REWIND_MB").is_none() && c.side == 3000 {
        assert!(
            previous == reverse,
            "stepping back changed a rendered frame"
        )
    }
    assert!(draw(true, 90)?.1 == hq.1);
    drop(input);
    render_thread.join().unwrap();
    Ok(())
}

#[test]
fn project_local_cuts_are_independent() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let source = tmp.path().join("test.osv");
    let a = Folder::create(tmp.path(), "wide")?;
    let b = Folder::create(tmp.path(), "short")?;
    let mut e = Edit::new(55);
    e.end = 32;
    save(Some(&a.root), &source, &e)?;
    e.end = 9;
    save(Some(&b.root), &source, &e)?;
    assert_eq!(read_edit(Some(&a.root), &source, 55)?.end, 32);
    assert_eq!(read_edit(Some(&b.root), &source, 55)?.end, 9);
    Ok(())
}
