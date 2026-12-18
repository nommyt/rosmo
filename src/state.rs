use crate::{
    edit::{Edit, Lut},
    media::{self, Clip, Decoder, Process},
};
use anyhow::{Context, Result};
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
    pub done: usize,
    pub total: usize,
    pub cancel: Arc<AtomicBool>,
}
type Preview = ((usize, usize), Vec<u8>);
type History = (Edit, Option<Arc<Lut>>);
enum Event {
    Tracking(usize, Box<Edit>, Result<crate::track::Track>),
    Music(usize, PathBuf, Option<f32>, Result<f32>),
    Loaded(usize, Result<Arc<Clip>>),
    Cover(PathBuf, Result<Vec<u8>>),
    Tile(usize, usize, Vec<u8>),
    StripDone(usize),
    Draw(usize, usize, bool, Result<Preview>),
    Progress(usize),
    Done(Result<PathBuf>),
}
struct Request {
    hq: bool,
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
            if (req.generation, req.hq) != last
                || decoder.as_ref().is_none_or(|d| {
                    if req.hq {
                        d.next != f + 1
                    } else {
                        d.next > f + 1 || d.next + 12 < f
                    }
                })
            {
                decoder = Some(if req.hq {
                    Decoder::detail(c, f)?
                } else {
                    Decoder::new(c, f, false)?
                });
                last = (req.generation, req.hq);
            }
            let d = decoder.as_mut().unwrap();
            d.advance(f)?;
            let dims = match (req.edit.format, req.hq) {
                (0, true) => (1920, 1080),
                (1, true) => (1080, 1920),
                (2, true) => (1440, 1440),
                (_, true) => (2880, 1440),
                (0, false) => (1280, 720),
                (1, false) => (720, 1280),
                (2, false) => (864, 864),
                (_, false) => (1536, 768),
            };
            let flow = d.motion.at(&d.frame, &c.rig, f, req.edit.flow);
            let data = d
                .frame
                .with_flow(&c.rig, f, &req.edit, req.lut.as_deref(), dims, flow);
            Ok((dims, data))
        };
        let result = draw();
        if result.is_err() {
            decoder = None
        }
        if tx
            .send(Event::Draw(req.generation, req.seq, req.hq, result))
            .is_err()
        {
            break;
        }
    }
}

pub struct State {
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
    pub ready: bool,
    pub hq: bool,
    pub detail_frame: Option<usize>,
    pub menu: Option<(f32, f32, usize)>,
    pub magnification: f32,
    wheel_at: Option<Instant>,
    detail_due: Option<Instant>,
    detail: Sender<Request>,
    cover_jobs: [Sender<PathBuf>; 2],
    audio: Vec<Process>,
    pub armed: bool,
    pub connect: bool,
    pub model: Option<Arc<crate::extensions::Model>>,
    pub assisted: bool,
    pub selection: Option<[f32; 4]>,
    pub show_box: bool,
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
    stop_strip: Arc<AtomicBool>,
    dirty: Option<Instant>,
    pub headless: bool,
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}
fn config_path(path: &Path) -> PathBuf {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    path.hash(&mut h);
    crate::extensions::data_dir()
        .join("edits")
        .join(format!("{:016x}.json", h.finish()))
}
fn read_edit(path: &Path, frames: usize) -> Result<Edit> {
    let dest = config_path(path);
    let e: Edit = if dest.exists() {
        serde_json::from_slice(&fs::read(dest)?)?
    } else {
        Edit::new(frames)
    };
    e.validate(frames)?;
    Ok(e)
}
pub fn saved(path: &Path, frames: usize) -> Result<History> {
    let e = read_edit(path, frames)?;
    let lut = e
        .lut
        .as_deref()
        .map(Lut::read)
        .transpose()
        .context("Could not load saved LUT")?;
    Ok((e, lut))
}
fn save(path: &Path, e: &Edit) -> Result<()> {
    let dest = config_path(path);
    let dir = dest.parent().unwrap();
    fs::create_dir_all(dir)?;
    let tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&tmp, e)?;
    tmp.persist(dest)?;
    Ok(())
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
        let (detail, rx_detail) = mpsc::channel();
        let out = tx.clone();
        thread::spawn(move || worker(rx_detail, out));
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
            ready: false,
            hq: true,
            detail_frame: None,
            menu: None,
            magnification: 1.,
            wheel_at: None,
            detail_due: None,
            detail,
            cover_jobs,
            audio: vec![],
            armed: false,
            connect: false,
            model: crate::extensions::Model::installed(),
            assisted: true,
            selection: None,
            show_box: false,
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
            stop_strip: Arc::default(),
            dirty: None,
            headless,
        };
        let mut paths: Vec<_> = rune::extra_args()
            .iter()
            .map(PathBuf::from)
            .filter(|p| p.exists())
            .collect();
        if paths.is_empty() && !cfg!(test) {
            for folder in ["Movies/DJI OSMO 360", "Videos/DJI OSMO 360"] {
                let p = home().join(folder);
                if p.is_dir() {
                    paths.push(p);
                    break;
                }
            }
        }
        if !paths.is_empty() && !cfg!(test) {
            s.import(&paths)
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
    pub fn import(&mut self, paths: &[PathBuf]) {
        let mut incoming = vec![];
        for p in paths {
            if p.is_dir() {
                if let Ok(entries) = fs::read_dir(p) {
                    incoming.extend(entries.flatten().map(|e| e.path()))
                }
            } else {
                incoming.push(p.clone())
            }
        }
        incoming.retain(|p| {
            p.extension().is_some_and(|e| e.eq_ignore_ascii_case("osv")) && p.is_file()
        });
        incoming.sort_by(|a, b| b.cmp(a));

        let mut first = None;
        for p in incoming {
            let path = p.canonicalize().unwrap_or(p);
            let i = self
                .items
                .iter()
                .position(|v| v.path == path)
                .unwrap_or_else(|| {
                    self.items.push(Item {
                        path,
                        cover: Pixels::new(),
                        bad: false,
                        requested: false,
                    });
                    self.items.len() - 1
                });
            first.get_or_insert(i);
        }
        if let Some(i) = first {
            self.select(i)
        } else {
            self.status = "Select an Osmo 360 .OSV file or a folder containing one".into()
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
        self.pause();
        self.stop_strip.store(true, Ordering::Relaxed);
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
        self.menu = None;
        self.detail_frame = None;
        self.detail_due = None;
        self.magnification = 1.;
        self.wheel_at = None;
        self.strip_busy = false;
        self.pending = false;
        self.loading = true;
        self.selected = Some(i);
        self.request_cover(i);
        self.clip = None;
        self.strip = (0..12).map(|_| Pixels::new()).collect();
        self.frame = 0;
        self.edit = Edit::new(1);
        self.lut = None;
        self.before = false;
        self.undo.clear();
        self.redo.clear();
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
            Event::Tracking(id, old, result) => {
                self.job = None;
                if id != self.generation {
                    return;
                }
                match result {
                    Ok(t) if *old == self.edit => {
                        let n = t.end - t.start;
                        let partial = t.start != old.start || t.end != old.end;
                        self.show_box = true;
                        self.change(|e| e.tracking = Some(t));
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
                        match read_edit(&c.path, c.frames) {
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
                        self.clip = Some(c.clone());
                        self.refresh();
                        self.strip_busy = true;
                        self.stop_strip = Arc::default();
                        let stop = self.stop_strip.clone();
                        let tx = self.tx.clone();
                        thread::spawn(move || {
                            media::filmstrip(&c, |i, pix| {
                                !stop.load(Ordering::Relaxed)
                                    && tx.send(Event::Tile(id, i, pix)).is_ok()
                            });
                            let _ = tx.send(Event::StripDone(id));
                        });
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
            Event::StripDone(id) if id == self.generation => self.strip_busy = false,
            Event::Tile(id, i, pix) if id == self.generation => {
                self.strip[i].set(160, 90, pix);
            }
            Event::Draw(id, seq, detail, result) if id == self.generation => {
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
                self.job = None;
                self.status = match result {
                    Ok(path) => format!("Exported {}", path.display()),
                    Err(e) => format!("{e:#}"),
                };
            }
            _ => {}
        }
    }
    pub fn refresh(&mut self) {
        let stationary = self.hq && self.playing.is_none();
        let detail = stationary && (self.detail_frame == Some(self.frame) || self.headless);
        self.detail_due = (stationary && !detail && self.live.is_none()).then(Instant::now);
        self.request_frame(detail)
    }
    fn request_frame(&mut self, detail: bool) {
        if let Some(c) = self.clip.clone() {
            self.seq += 1;
            let mut edit = self.edit.clone();
            if let Some(cam) = self.live {
                edit.camera = cam;
                edit.tracking = None;
                edit.keys.clear()
            }
            if self.before {
                edit.tone = [0.; 5];
                edit.grade = [0.; 7];
                edit.lut = None;
            }
            let channel = if detail { &self.detail } else { &self.draw };
            self.pending = channel
                .send(Request {
                    hq: detail,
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
    fn busy(&self) -> bool {
        self.detail_due.is_some()
            || self.music_pending
            || self.sound_due.is_some()
            || self.pending
            || self.loading
            || self.covers > 0
            || self.strip_busy
            || self.job.is_some()
    }
    pub fn poll(&mut self, _: f64, tx: &mut Tx) -> bool {
        let mut changed = false;
        while let Ok(event) = self.rx.try_recv() {
            self.apply(event);
            changed = true
        }
        if let (Some((at, start)), Some(c)) = (self.playing, &self.clip) {
            let f = start + (at.elapsed().as_secs_f64() * c.fps) as usize;
            if f >= self.edit.end {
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
            .detail_due
            .is_some_and(|t| t.elapsed() >= Duration::from_millis(180))
            && !self.pending
        {
            self.detail_due = None;
            if self.hq && self.playing.is_none() && self.live.is_none() {
                self.request_frame(true)
            }
        }
        if self.playing.is_some() && self.frame >= self.left + self.span() {
            self.left = self.frame.min(self.frames() - self.span())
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
            && let Err(e) = save(&c.path, &self.edit)
        {
            self.status = format!("Could not save edit: {e}");
        }
    }
    pub fn pause(&mut self) {
        self.playing = None;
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
            if let Some(t) = &mut e.tracking {
                t.trim(left, frame + usize::from(!left))
            }
        })
    }
    pub fn arm(&mut self) {
        if self.job.is_some() {
            return;
        }
        self.selection = None;
        self.connect = false;
        self.armed = !self.armed;
        if self.armed {
            self.pause();
            if !(self.edit.start..self.edit.end).contains(&self.frame) {
                self.seek(self.edit.start)
            }
            self.tab = 0;
        }
    }
    pub fn track(&mut self, selection: [f32; 4]) {
        self.selection = None;
        self.armed = false;
        let Some(c) = self.clip.clone() else { return };
        if self.job.is_some() {
            return;
        }
        let start = self.frame;
        let old = self.edit.clone();
        let id = self.generation;
        let tx = self.tx.clone();
        let stop = Arc::<AtomicBool>::default();
        self.job = Some(Job {
            done: 0,
            total: old.end - old.start,
            cancel: stop.clone(),
            still: false,
        });
        let model = self.model.clone().filter(|_| self.assisted);
        let join = self.connect;
        self.status = if model.is_some() {
            "AI tracking locally…"
        } else {
            "Tracking subject…"
        }
        .into();
        thread::spawn(move || {
            let mut e = old.clone();
            if join && let Some(t) = &old.tracking {
                // Resolve the selected box against the exact view at pointer-up
                // before changing the analysis bounds and their easing.
                e.camera = old.at(start);
                e.keys.clear();
                e.tracking = None;
                if start >= t.end {
                    e.start = e.start.max(t.end)
                } else if start < t.start {
                    e.end = e.end.min(t.start)
                } else if t.estimated(start) {
                    e.start = start;
                    while e.start > old.start && t.estimated(e.start - 1) {
                        e.start -= 1
                    }
                    e.end = start + 1;
                    while e.end < old.end && t.estimated(e.end) {
                        e.end += 1
                    }
                }
            }
            let result = crate::track::follow(&c, &e, start, selection, model, |i| {
                !stop.load(Ordering::Relaxed)
                    && (!i.is_multiple_of(4) || tx.send(Event::Progress(i)).is_ok())
            })
            .map(|t| match old.tracking.as_ref().filter(|_| join) {
                Some(prev) => prev.join(&t, &c, old.level),
                None => t,
            });
            let _ = tx.send(Event::Tracking(id, Box::new(old), result));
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
        let fov = (cam[3] / scale).clamp(35., 145.);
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
        let c = self.clip.clone().context("Select a clip")?;
        anyhow::ensure!(
            fs::metadata(path)?.len() < 64_000_000,
            "Track file too large"
        );
        let pack: crate::track::File = serde_json::from_slice(&fs::read(path)?)?;
        anyhow::ensure!(
            pack.version == 1
                && Some(std::ffi::OsStr::new(&pack.source)) == c.path.file_name()
                && pack.frames == c.frames
                && pack.track.valid(c.frames)
                && (pack.track.fps - c.fps as f32).abs() < 0.01,
            "Track must match the original clip"
        );
        self.change(|e| {
            let mut t = pack.track;
            if e.level != 2 {
                t.rebase(&c.rig, 2, e.level)
            }
            e.tracking = Some(t);
        });
        self.show_box = true;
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
            still: true,
            done: 0,
            total: 1,
            cancel: Arc::default(),
        });
        thread::spawn(move || {
            let result = crate::snapshot(&c, &e, lut.as_deref(), frame, &path);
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
        if self.clip.is_none() {
            return false;
        }
        match &k.key {
            _ if k.is_command('z') => self.restore(k.mods.shift),
            Key::Text(_) if k.mods.cmd => return false,
            Key::Text(t) if t == " " => self.toggle(),
            Key::Text(t) if t == "k" => self.keyframe(),
            Key::Text(t) if t == "i" => self.trim(true),
            Key::Text(t) if t == "o" => self.trim(false),
            Key::Text(t) if t == "m" => self.mute(),
            Key::Text(t) if t == "b" => {
                self.before = !self.before;
                self.refresh()
            }
            Key::Escape => {
                self.menu = None;
                self.armed = false;
                self.selection = None;
                self.live = None;
                self.refresh()
            }
            Key::Left => self.seek(self.frame.saturating_sub(1)),
            Key::Right => self.seek(self.frame + 1),
            _ => return false,
        }
        true
    }
}

fn histogram(rgba: &[u8]) -> Vec<u8> {
    let mut bins = [[0u32; 3]; 240];
    for px in rgba.as_chunks::<4>().0.iter().step_by(4) {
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
    thread::spawn(move || worker(requests, out));
    let draw = |hq: bool, frame: usize| -> Result<_> {
        let e = Edit::new(c.frames);
        input
            .send(Request {
                hq,
                frame,
                edit: e,
                clip: c.clone(),
                seq: frame,
                generation: 1,
                lut: None,
            })
            .unwrap();
        let Event::Draw(_, _, _, result) = events.recv()? else {
            unreachable!()
        };
        result
    };
    assert_eq!(draw(false, 0)?.0, (1280, 720));
    let start = Instant::now();
    for f in 1..=90 {
        draw(false, f)?;
    }
    println!(
        "720p preview worker {:.2} frames/s",
        90. / start.elapsed().as_secs_f64()
    );
    let start = Instant::now();
    let hq = draw(true, 90)?;
    assert_eq!(hq.0, (1920, 1080));
    let first = start.elapsed();
    let start = Instant::now();
    assert_eq!(hq.1, draw(true, 90)?.1);
    println!(
        "Source refresh {first:?}, cached redraw {:?}",
        start.elapsed()
    );
    Ok(())
}
