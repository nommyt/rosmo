use super::*;
use anyhow::ensure;
use rosmo::{
    composite::Mixer,
    sequence::{Change, Kind, Segment, Timeline},
};

struct Draw {
    doc: Arc<Timeline>,
    frame: usize,
    id: usize,
}
enum Reply {
    Frame(usize, u64, Result<Preview>),
    Added(usize, u64, Result<Box<Segment>>),
}
pub struct Studio {
    root: PathBuf,
    pub active: bool,
    pub doc: Arc<Timeline>,
    pub index: usize,
    pub frame: usize,
    pub pixels: Pixels,
    pub ready: bool,
    pub message: String,
    pub playing: Option<(Instant, usize)>,
    pub muted: bool,
    pub ghost: Option<(f32, String)>,
    pub tab: u8,
    pub zoom: usize,
    pub left: usize,
    undo: Vec<Arc<Timeline>>,
    redo: Vec<Arc<Timeline>>,
    audio: Vec<Process>,
    draw: Sender<Draw>,
    tx: Sender<Reply>,
    rx: Receiver<Reply>,
    id: usize,
    pending: bool,
    adding: bool,
    headless: bool,
}
impl Studio {
    pub fn new(root: PathBuf, headless: bool) -> Self {
        let (draw, jobs) = mpsc::channel::<Draw>();
        let (tx, rx) = mpsc::channel();
        let send = tx.clone();
        thread::spawn(move || {
            let mut mixer = Mixer::default();
            let mut previous: Option<Arc<Timeline>> = None;
            loop {
                let mut req = match jobs.recv_timeout(Duration::from_secs(12)) {
                    Ok(req) => req,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        mixer = Mixer::default();
                        continue;
                    }
                };
                for next in jobs.try_iter() {
                    req = next;
                }
                if let Some(old) = &previous
                    && !Arc::ptr_eq(old, &req.doc)
                {
                    mixer.update(old, &req.doc);
                }
                previous = Some(req.doc.clone());
                let dims = req.doc.output.edit().monitor(false, false);
                let result = mixer
                    .frame(&req.doc, req.frame, dims)
                    .map(|pixels| (dims, pixels));
                if send
                    .send(Reply::Frame(req.id, req.doc.revision, result))
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            root,
            headless,
            active: false,
            doc: Arc::default(),
            index: 0,
            frame: 0,
            pixels: Pixels::new(),
            ready: false,
            message: String::new(),
            playing: None,
            muted: true,
            ghost: None,
            tab: 0,
            zoom: 1,
            left: 0,
            undo: vec![],
            redo: vec![],
            audio: vec![],
            draw,
            tx,
            rx,
            id: 0,
            pending: false,
            adding: false,
        }
    }
    pub fn reload(&mut self) {
        self.stop();
        match Timeline::open(&self.root) {
            Ok(t) => {
                if self.doc.revision != t.revision {
                    self.undo.clear();
                    self.redo.clear();
                    self.doc = t.into();
                    self.index = 0;
                    self.left = 0;
                    self.zoom = 1;
                    self.frame = 0;
                }
                self.message.clear();
                self.refresh()
            }
            Err(e) => self.message = e.to_string(),
        }
    }
    pub fn span(&self) -> usize {
        self.doc.total().div_ceil(self.zoom).max(1)
    }
    pub fn scale(&mut self, more: bool) {
        self.zoom = if more {
            (self.zoom * 2).min(256).min(self.doc.total().max(1))
        } else {
            (self.zoom / 2).max(1)
        };
        self.left = self
            .frame
            .saturating_sub(self.span() / 2)
            .min(self.doc.total().saturating_sub(self.span()));
    }
    fn refresh(&mut self) {
        let total = self.doc.total();
        if total == 0 {
            self.frame = 0;
            self.left = 0;
            self.ready = false;
            self.pending = false;
            return;
        }
        self.frame = self.frame.min(total - 1);
        self.left = self.left.min(total.saturating_sub(self.span()));
        if self.frame < self.left || self.frame >= self.left + self.span() {
            self.left = self
                .frame
                .saturating_sub(self.span() / 3)
                .min(total.saturating_sub(self.span()));
        }
        self.id += 1;
        self.pending = self
            .draw
            .send(Draw {
                doc: self.doc.clone(),
                frame: self.frame,
                id: self.id,
            })
            .is_ok();
        if self.headless {
            while self.pending {
                let Ok(reply) = self.rx.recv_timeout(Duration::from_secs(15)) else {
                    break;
                };
                self.reply(reply)
            }
        }
    }
    fn reply(&mut self, r: Reply) {
        match r {
            Reply::Frame(id, rev, res)
                if rev == self.doc.revision && (id == self.id || self.playing.is_some()) =>
            {
                if id == self.id {
                    self.pending = false;
                }
                match res {
                    Ok(((w, h), pix)) => {
                        self.pixels.set(w as u32, h as u32, pix);
                        self.ready = true;
                    }
                    Err(e) => {
                        self.stop();
                        self.ready = false;
                        self.message = format!("{e:#}");
                    }
                }
            }
            Reply::Added(index, rev, part) => {
                self.adding = false;
                let result = part.and_then(|c| {
                    ensure!(rev == self.doc.revision, "Timeline changed. Add clip again");
                    let mut t = (*self.doc).clone();
                    t.insert(index, *c)?;
                    self.commit(t, index, true)
                });
                if let Err(e) = result {
                    self.message = format!("{e:#}")
                }
            }
            _ => {}
        }
    }
    pub fn poll(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        while let Ok(reply) = self.rx.try_recv() {
            self.reply(reply);
            changed = true;
        }
        if let Some((start, first)) = self.playing {
            let f = first + (start.elapsed().as_secs_f64() * self.doc.fps) as usize;
            if f >= self.doc.total() {
                self.stop();
            }
            if f != self.frame {
                self.frame = f;
                self.refresh();
                changed = true;
            }
        }
        if self.pending || self.adding || self.playing.is_some() {
            tx.wake_after(Duration::from_millis(8));
        }
        changed
    }
    pub fn stop(&mut self) {
        self.audio.clear();
        self.playing = None;
    }
    pub fn toggle(&mut self) {
        if self.playing.is_some() || self.doc.clips.is_empty() {
            self.stop();
            return;
        }
        if self.frame + 1 >= self.doc.total() {
            self.seek(0);
        }
        if !self.muted {
            match self.doc.listen(self.frame) {
                Ok(p) => self.audio = p,
                Err(e) => self.message = e.to_string(),
            }
        }
        self.playing = Some((Instant::now(), self.frame));
    }
    pub fn mute(&mut self) {
        self.muted = !self.muted;
        if self.playing.is_some() {
            self.stop();
            self.toggle();
        }
    }
    pub fn seek(&mut self, f: usize) {
        self.stop();
        self.frame = f;
        self.refresh()
    }
    fn commit(&mut self, mut t: Timeline, index: usize, jump: bool) -> Result<()> {
        t.save(&self.root)?;
        self.undo.push(self.doc.clone());
        if self.undo.len() > 50 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.install(t, index, jump);
        Ok(())
    }
    fn install(&mut self, t: Timeline, index: usize, jump: bool) {
        self.stop();
        self.message.clear();
        self.index = index.min(t.clips.len().saturating_sub(1));
        if jump && let Some(s) = t.spans().get(self.index) {
            self.frame = s.start;
        } else if let Some((old, new)) = self.doc.clips.get(self.index).zip(t.clips.get(self.index))
            && old.speed != new.speed
        {
            // Keep looking at the same source time while stepping through speeds.
            let span = self.doc.spans()[self.index];
            let local = self.frame.clamp(span.start, span.end - 1) - span.start;
            let offset = (local as f64 * old.speed / new.speed).round() as usize;
            self.frame = t.spans()[self.index].start + offset.min(new.len_at(t.fps) - 1);
        }
        self.doc = t.into();
        self.refresh()
    }
    pub fn restore(&mut self, redo: bool) {
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let Some(prev) = from.last() else { return };
        let mut t = (**prev).clone();
        t.revision = self.doc.revision;
        if let Err(e) = t.save(&self.root) {
            self.message = e.to_string();
            return;
        }
        from.pop();
        to.push(self.doc.clone());
        self.install(t, self.index, true);
    }
    pub fn update(&mut self, edit: impl FnOnce(&mut Timeline)) {
        let mut t = (*self.doc).clone();
        edit(&mut t);
        if let Err(e) = self.commit(t, self.index, false) {
            self.message = e.to_string();
        }
    }
    pub fn change(&mut self, op: Change) {
        let mut t = (*self.doc).clone();
        let (index, jump) = match &op {
            Change::Move { to, .. } => (*to, true),
            Change::Split { index, .. } => (*index + 1, true),
            Change::Remove { index } => (*index, true),
            _ => (self.index, false),
        };
        if let Err(e) = t.change(op).and_then(|_| self.commit(t, index, jump)) {
            self.message = e.to_string();
        }
    }
    pub fn split(&mut self) {
        let Some(c) = self.doc.clips.get(self.index) else {
            return;
        };
        let span = self.doc.spans()[self.index];
        if !(span.start..span.end).contains(&self.frame) {
            self.message = "Place the playhead inside the selected clip".into();
            return;
        }
        let frame = c.source_frame(self.frame - span.start, self.doc.fps);
        self.change(Change::Split {
            index: self.index,
            frame,
        })
    }
    pub fn transition(&mut self, kind: Kind, frames: usize) {
        let index = self.index;
        self.change(Change::Transition {
            index,
            kind,
            frames: if kind == Kind::Cut { 0 } else { frames.max(1) },
        });
        if self.message.is_empty() && index + 1 < self.doc.clips.len() {
            self.seek(self.doc.spans()[index + 1].start + self.doc.clips[index].join.frames / 2);
        }
    }
    pub fn music(&mut self, path: PathBuf) {
        self.change(Change::Music {
            path,
            start: Some(self.frame as f64 / self.doc.fps),
            offset: None,
            duration: None,
            volume: None,
            fade_in: None,
            fade_out: None,
        });
        self.tab = 1;
    }
}
impl State {
    pub fn workspace(&mut self, on: bool) {
        self.pause();
        self.flush();
        self.menu = None;
        self.studio.stop();
        self.studio.active = on;
        if on {
            self.studio.reload();
        } else if self.selected.is_none() && !self.items.is_empty() {
            let target = self
                .studio
                .doc
                .clips
                .get(self.studio.index)
                .and_then(|c| self.items.iter().position(|item| item.path == c.source))
                .unwrap_or(0);
            self.select(target);
        }
    }
    pub fn add_part(&mut self, i: usize, index: usize) {
        if !self.studio.active {
            self.workspace(true);
        }
        if self.studio.adding {
            return;
        }
        let Some(item) = self.items.get(i) else {
            return;
        };
        let path = item.path.clone();
        let root = self.studio.root.clone();
        let current = self
            .clip
            .as_ref()
            .filter(|c| c.path == path)
            .map(|c| crate::agent::segment(c, self.edit.clone()));
        let rev = self.studio.doc.revision;
        let index = index.min(self.studio.doc.clips.len());
        let load = move || {
            let part = if let Some(c) = current {
                Ok(c)
            } else {
                Clip::load(&path).and_then(|c| {
                    Ok(crate::agent::segment(
                        &c,
                        read_edit(Some(&root), &path, c.frames)?,
                    ))
                })
            };
            Reply::Added(index, rev, part.map(Box::new))
        };
        self.studio.stop();
        self.studio.message = "Adding clip…".into();
        self.studio.adding = true;
        if self.headless {
            self.studio.reply(load());
        } else {
            let tx = self.studio.tx.clone();
            thread::spawn(move || {
                let _ = tx.send(load());
            });
        }
    }
    pub fn sequence_export(&mut self) {
        if self.job.is_some() || self.studio.doc.clips.is_empty() {
            return;
        }
        self.studio.stop();
        let path = match Folder::output(&self.studio.root, Path::new("Timeline"), None) {
            Ok(p) => p,
            Err(e) => {
                self.studio.message = e.to_string();
                return;
            }
        };
        let doc = self.studio.doc.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.job = Some(Job {
            still: false,
            started: Instant::now(),
            done: 0,
            total: doc.total(),
            cancel: cancel.clone(),
        });
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = doc.export(&path, |i| {
                !cancel.load(Ordering::Relaxed) && tx.send(Event::Progress(i)).is_ok()
            });
            let _ = tx.send(Event::Done(result.map(|_| path)));
        });
    }
}
