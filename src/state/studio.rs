use super::*;
use anyhow::ensure;
use rosmo::{
    composite::Mixer,
    history::Action,
    sequence::{Change, Kind, Segment, Timeline},
};

struct Draw {
    index: usize,
    doc: Arc<Timeline>,
    live: Option<(usize, [f32; 4])>,
    frame: usize,
    id: usize,
}
enum Reply {
    Frame(usize, u64, Result<Preview>, Option<[f32; 4]>),
    Added(usize, u64, Result<Box<Segment>>),
}
type CurveDraft = (usize, u64, Vec<(usize, f64)>);
#[derive(Default)]
pub struct CurveEditor {
    pub open: bool,
    pub selected: usize,
    pub draft: Option<CurveDraft>,
}
pub struct Studio {
    pub curve: CurveEditor,
    root: PathBuf,
    pub captions: Option<crate::ui::captions::Panel>,
    pub active: bool,
    pub doc: Arc<Timeline>,
    pub index: usize,
    pub frame: usize,
    pub pixels: Pixels,
    pub ready: bool,
    pub tracked_box: Option<[f32; 4]>,
    pub message: String,
    pub playing: Option<(Instant, usize)>,
    // Exclusive end and return frame for a transition audition.
    audition: Option<(usize, usize)>,
    pub muted: bool,
    pub ghost: Option<(f32, String)>,
    pub selecting: bool,
    pub search: Option<[f32; 3]>,
    pub track_tool: crate::track::Tool,
    pub selection: Option<[f32; 4]>,
    pub tab: u8,
    pub lane: usize,
    pub history: Option<(u64, rosmo::history::Log)>,
    pub(super) live: Option<(usize, [f32; 4])>,
    wheel: Option<(Instant, usize, usize, u64)>,
    pub zoom: usize,
    pub left: usize,
    audio: Vec<Process>,
    draw: Option<Sender<Draw>>,
    worker: Option<thread::JoinHandle<()>>,
    tx: Sender<Reply>,
    rx: Receiver<Reply>,
    id: usize,
    pending: bool,
    adding: bool,
    headless: bool,
}
impl Drop for Studio {
    fn drop(&mut self) {
        // Let interactive workspace switches proceed immediately. Headless
        // runs can exit the process as soon as the last frame is captured.
        self.draw.take();
        if self.headless
            && let Some(worker) = self.worker.take()
        {
            let _ = worker.join();
        }
    }
}
impl Studio {
    pub fn new(root: PathBuf, headless: bool) -> Self {
        let (draw, jobs) = mpsc::channel::<Draw>();
        let (tx, rx) = mpsc::channel();
        let send = tx.clone();
        let worker = thread::spawn(move || {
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
                    .preview(&req.doc, req.frame, dims, req.live)
                    .map(|pixels| (dims, pixels));
                let bounds = req
                    .doc
                    .locate(req.frame, req.index)
                    .and_then(|(i, f)| mixer.tracking_box(i, f));
                if send
                    .send(Reply::Frame(req.id, req.doc.revision, result, bounds))
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            root,
            curve: CurveEditor::default(),
            headless,
            captions: None,
            active: false,
            doc: Arc::default(),
            index: 0,
            frame: 0,
            pixels: Pixels::new(),
            ready: false,
            tracked_box: None,
            message: String::new(),
            playing: None,
            audition: None,
            muted: true,
            ghost: None,
            selecting: false,
            search: None,
            track_tool: Default::default(),
            selection: None,
            tab: 0,
            lane: 0,
            history: None,
            live: None,
            wheel: None,
            zoom: 1,
            left: 0,
            audio: vec![],
            draw: Some(draw),
            worker: Some(worker),
            tx,
            rx,
            id: 0,
            pending: false,
            adding: false,
        }
    }
    pub fn toggle_history(&mut self) {
        self.captions = None;
        if self.history.take().is_none() {
            self.read_history();
        }
    }
    fn read_history(&mut self) {
        let revision = self.doc.revision;
        match rosmo::history::inspect(&Timeline::path(&self.root), revision) {
            Ok(log) => self.history = Some((revision, log)),
            Err(e) => {
                self.history = None;
                self.message = e.to_string();
            }
        }
    }
    pub fn reload(&mut self) {
        self.captions = None;
        self.stop();
        match Timeline::open(&self.root) {
            Ok(t) => {
                if self.doc.revision != t.revision {
                    self.doc = t.into();
                    self.lane = 0;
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
        if self
            .history
            .as_ref()
            .is_some_and(|(r, _)| *r != self.doc.revision)
        {
            self.read_history()
        }
        self.show(false)
    }
    fn show(&mut self, repeated: bool) {
        self.search = None;
        self.cancel_selection();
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
        // Keep the playhead and scroll position moving on repeated samples.
        // Leave an in-flight render for the same image eligible to arrive.
        if repeated && (self.ready || self.pending) {
            return;
        }
        self.submit(self.doc.clone());
    }
    pub fn preview_connection(
        &mut self,
        index: usize,
        frame: usize,
        curve: Option<rosmo::edit::Curve>,
    ) {
        let Some(curve) = curve else {
            return self.refresh();
        };
        let mut doc = (*self.doc).clone();
        let Some(part) = doc.clips.get_mut(index) else {
            return;
        };
        if Arc::make_mut(&mut part.edit).connect(frame, curve).is_ok() {
            self.submit(Arc::new(doc));
        }
    }
    pub(super) fn preview_effect(&mut self, kind: Option<rosmo::effects::Kind>) {
        let Some(kind) = kind else {
            return self.refresh();
        };
        let Some((i, frame)) = self.doc.locate(self.frame, self.index) else {
            return;
        };
        let mut doc = (*self.doc).clone();
        let part = &mut doc.clips[i];
        Arc::make_mut(&mut part.edit).audition(kind, frame, part.frames);
        self.submit(Arc::new(doc));
    }
    fn submit(&mut self, doc: Arc<Timeline>) {
        self.id += 1;
        self.pending = self
            .draw
            .as_ref()
            .expect("active studio")
            .send(Draw {
                index: self.index,
                doc,
                live: self.live,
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
            Reply::Frame(id, rev, res, bounds)
                if rev == self.doc.revision && (id == self.id || self.playing.is_some()) =>
            {
                if id == self.id {
                    self.pending = false;
                }
                match res {
                    Ok(((w, h), pix)) => {
                        self.pixels.set(w as u32, h as u32, pix);
                        self.tracked_box = bounds;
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
            if let Some((end, center)) = self.audition
                && f >= end
            {
                self.seek(center);
                changed = true;
            } else if f >= self.doc.total() {
                self.seek(self.doc.total().saturating_sub(1));
                changed = true;
            } else if f != self.frame {
                let repeated = self.live.is_none() && self.doc.repeated_sample(self.frame, f);
                self.frame = f;
                self.show(repeated);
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
        self.audition = None;
    }
    pub fn cancel_selection(&mut self) {
        if self.selecting {
            self.message.clear();
        }
        self.selecting = false;
        self.selection = None;
        if self.search.take().is_some() {
            self.submit(self.doc.clone())
        }
    }
    pub fn look(&mut self, view: Option<[f32; 3]>) {
        if !self.selecting {
            return;
        }
        self.search = view;
        let Some(view) = view else {
            return self.submit(self.doc.clone());
        };
        let mut doc = (*self.doc).clone();
        let edit = Arc::make_mut(&mut doc.clips[self.index].edit);
        doc.output.apply(edit);
        if crate::track::scout(edit, view).is_ok() {
            self.submit(Arc::new(doc));
        }
    }
    pub fn arm_subject(&mut self, index: usize, tool: crate::track::Tool) {
        if self.selecting {
            self.cancel_selection();
            return;
        }
        self.stop();
        if let Err(e) = self.doc.track_seed(index, self.frame).and_then(|seed| {
            let part = &self.doc.clips[index];
            tool.range(&part.edit, part.start..part.end, seed)
        }) {
            self.message = e.to_string();
            return;
        }
        self.index = index;
        self.selecting = true;
        self.track_tool = tool;
        self.message = format!("{} · Drag a box · Esc to cancel", tool.name());
    }
    pub(super) fn finish_track(
        &mut self,
        mut t: Timeline,
        index: usize,
        tool: crate::track::Tool,
    ) -> Result<()> {
        t.save_action(&self.root, Action::Edit(tool.name()))?;
        self.tab = 3;
        self.install(t, index, false);
        self.message = format!("{} · Drag blue handles to trim", tool.name());
        Ok(())
    }
    pub fn toggle(&mut self) {
        if self.selecting {
            return;
        }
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
            let audition = self.audition;
            self.stop();
            self.toggle();
            self.audition = audition;
        }
    }
    pub fn preview_move(&mut self, index: usize, first: usize, last: usize) {
        let Some(c) = self.doc.clips.get(index) else {
            return;
        };
        let Some(range) = c.output_range(first..last + 1, self.doc.fps) else {
            return;
        };
        let offset = self.doc.spans()[index].start;
        let back = self.frame;
        self.index = index;
        self.seek(offset + range.start);
        self.toggle();
        if self.playing.is_some() {
            self.audition = Some((offset + range.end, back));
        }
    }
    pub fn preview_transition(&mut self) {
        let i = self.index;
        let spans = self.doc.spans();
        let Some(next) = spans.get(i + 1) else { return };
        let middle = next.start + self.doc.clips[i].join.frames / 2;
        let pad = (self.doc.fps * 0.8).ceil() as usize;
        let head = spans[i].start
            + i.checked_sub(1)
                .map_or(0, |p| self.doc.clips[p].join.frames);
        let tail = next.end - self.doc.clips[i + 1].join.frames;
        self.seek(next.start.saturating_sub(pad).max(head));
        self.toggle();
        if self.playing.is_some() {
            self.audition = Some(((spans[i].end + pad).min(tail), middle));
        }
    }
    pub fn seek(&mut self, f: usize) {
        self.stop();
        self.frame = f;
        self.refresh()
    }
    fn commit(&mut self, mut t: Timeline, index: usize, jump: bool) -> Result<()> {
        t.save(&self.root)?;
        self.install(t, index, jump);
        Ok(())
    }
    fn install(&mut self, t: Timeline, index: usize, jump: bool) {
        self.live = None;
        self.wheel = None;
        self.stop();
        self.message.clear();
        self.curve.draft = None;
        self.lane = self.lane.min(t.more_music.len());
        self.index = index.min(t.clips.len().saturating_sub(1));
        if jump && let Some(s) = t.spans().get(self.index) {
            self.frame = s.start;
        } else if let Some((old, new)) = self.doc.clips.get(self.index).zip(t.clips.get(self.index))
            && (old.speed != new.speed || old.curve != new.curve)
        {
            // Keep looking at the same source time while stepping through speeds.
            let span = self.doc.spans()[self.index];
            let local = self.frame.clamp(span.start, span.end - 1) - span.start;
            let offset = new.local_frame(old.source_frame(local, self.doc.fps), t.fps);
            self.frame = t.spans()[self.index].start + offset.min(new.len_at(t.fps) - 1);
        }
        self.doc = t.into();
        self.refresh()
    }
    pub fn restore(&mut self, redo: bool) {
        self.captions = None;
        let mut t = (*self.doc).clone();
        if let Err(e) = t.save_action(&self.root, if redo { Action::Redo } else { Action::Undo }) {
            self.message = e.to_string();
            return;
        }
        self.install(
            t,
            self.index,
            self.tab != 3 && !(self.tab == 0 && self.curve.open),
        );
    }
    pub fn update(&mut self, edit: impl FnOnce(&mut Timeline)) {
        let mut t = (*self.doc).clone();
        edit(&mut t);
        if let Err(e) = self.commit(t, self.index, false) {
            self.message = e.to_string();
        }
    }
    pub fn change(&mut self, op: Change) {
        if let Change::CameraMove { index, .. }
        | Change::CameraEffect { index, .. }
        | Change::KeyRange { index, .. }
        | Change::Connection { index, .. }
        | Change::Stabilize { index, .. }
        | Change::Bank { index, .. }
        | Change::Follow { index, .. }
        | Change::BakeTrack { index }
        | Change::MoveKeyframe { index, .. } = op
        {
            self.camera_change(index, op, false);
            return;
        }
        let mut t = (*self.doc).clone();
        let (index, jump) = match &op {
            Change::Move { to, .. } => (*to, true),
            Change::Highlights { index, .. } => (*index, true),
            Change::Duplicate { index } | Change::Split { index, .. } => (*index + 1, true),
            Change::Remove { index } => (*index, true),
            _ => (self.index, false),
        };
        let resume = self.playing.is_some()
            && matches!(&op, Change::SpeedRamp { .. } | Change::Speed { .. });
        let appending = matches!(
            op,
            Change::DetachAudio { .. } | Change::AddAudio { .. } | Change::SplitAudio { .. }
        );
        let sound = appending
            || matches!(
                op,
                Change::Audio { .. }
                    | Change::RemoveAudio { .. }
                    | Change::Volume { .. }
                    | Change::Music { .. }
                    | Change::ClearMusic
            );
        let marker = matches!(op, Change::Mark { .. });
        let visual_only = matches!(
            &op,
            Change::Grade { .. }
                | Change::CopyColor { .. }
                | Change::Caption { .. }
                | Change::SplitCaption { .. }
                | Change::RemoveCaption { .. }
                | Change::CaptionVisibility { .. }
                | Change::CaptionStyle { .. }
                | Change::ImportSrt { .. }
        );
        let label = match &op {
            Change::Grade { .. } => "Grade shot",
            Change::Caption { .. } => "Edit caption",
            Change::SplitCaption { .. } => "Split caption",
            Change::RemoveCaption { .. } => "Remove caption",
            Change::CaptionVisibility { .. } => "Caption visibility",
            Change::CaptionStyle { .. } => "Style captions",
            Change::ImportSrt { .. } => "Import subtitles",
            Change::Mark { .. } => "Marker",
            Change::Highlights { .. } => "Keep highlights",
            Change::CopyColor { .. } => "Copy color",
            Change::Duplicate { .. } => "Duplicate shot",
            Change::Remove { .. } => "Remove shot",
            Change::Split { .. } => "Split shot",
            Change::Move { .. } => "Move shot",
            Change::Speed { .. } => "Speed",
            Change::SpeedRamp { .. } => "Speed curve",
            Change::Volume { .. } => "Volume",
            Change::Transition { .. } => "Transition",
            Change::Trim { .. } => "Trim",
            Change::Music { .. } | Change::ClearMusic => "Music",
            Change::DetachAudio { .. } => "Detach audio",
            Change::Audio { .. } => "Edit audio",
            Change::SplitAudio { .. } => "Split audio",
            Change::AddAudio { .. } => "Add audio",
            Change::RemoveAudio { .. } => "Remove audio",
            Change::Motion { .. } => "Camera motion",
            _ => "Camera keys",
        };
        if let Err(e) = t
            .change(op)
            .and_then(|_| t.save_action(&self.root, Action::Edit(label)))
        {
            self.message = e.to_string();
        } else {
            if marker {
                // A marker does not change a pixel or a sample. Do not
                // interrupt the playback clock, monitoring or decoder.
                self.message.clear();
                self.history = None;
                self.doc = t.into();
                if self.pending {
                    self.refresh();
                }
            } else if sound {
                self.message.clear();
                self.history = None;
                self.lane = if appending {
                    self.tab = 1;
                    t.more_music.len()
                } else {
                    self.lane.min(t.more_music.len())
                };
                self.doc = t.into();
                // Keep the video decoder and playback clock alive. Only restart the mix.
                if self.playing.is_some() && !self.muted {
                    self.audio.clear();
                    match self.doc.listen(self.frame) {
                        Ok(p) => self.audio = p,
                        Err(e) => self.message = e.to_string(),
                    }
                }
                if self.pending {
                    self.refresh();
                }
            } else if visual_only {
                self.message.clear();
                self.wheel = None;
                self.doc = t.into();
                self.refresh();
            } else {
                self.install(t, index, jump);
                if resume {
                    self.toggle()
                }
            }
        }
    }
    pub fn camera(&self) -> Option<(usize, usize, [f32; 4])> {
        let (i, f) = self.doc.locate(self.frame, self.index)?;
        let e = &self.doc.clips[i].edit;
        if self.doc.output.format == 3 || e.tracking_at(f) {
            return None;
        }
        let cam = if let Some((_, cam)) = self.live.filter(|l| l.0 == i) {
            cam
        } else if self.doc.output.format == 1 && e.format != 1 {
            e.portrait_at(f)
        } else {
            e.at(f)
        };
        Some((i, f, cam))
    }
    pub fn camera_key(&mut self, fix: bool) {
        let Some((index, frame, cam)) = self.camera() else {
            self.message = "Choose a reframed, untracked frame".into();
            return;
        };
        let c = &self.doc.clips[index];
        let op = if !fix && c.edit.keys.binary_search_by_key(&frame, |k| k.0).is_ok() {
            Change::RemoveKeyframe { index, frame }
        } else {
            Change::Keyframe {
                index,
                frame,
                camera: Some(cam),
                radius: fix
                    .then_some((2. * c.fps * c.speed_at(frame as f64)).round().max(1.) as usize),
            }
        };
        self.camera_change(index, op, false);
    }
    // A camera change does not affect duration or audio. Keep the same
    // playback clock, decoder and audio stream throughout the gesture.
    fn camera_change(&mut self, index: usize, op: Change, merge: bool) {
        let mut t = (*self.doc).clone();
        self.live = None;
        let action = if matches!(op, Change::CameraEffect { .. }) {
            Action::Edit("Camera effect")
        } else if matches!(op, Change::Stabilize { .. }) {
            Action::Edit("Stitching and stabilization")
        } else if matches!(op, Change::KeyRange { .. }) {
            Action::Edit("Camera key range")
        } else if matches!(op, Change::Connection { .. }) {
            Action::Edit("Camera curve")
        } else if merge {
            Action::Merge("Camera")
        } else {
            Action::Edit("Camera")
        };
        if let Err(e) = t.change(op).and_then(|_| t.save_action(&self.root, action)) {
            self.message = e.to_string();
            self.refresh();
            return;
        }
        self.wheel = None;
        self.index = index;
        self.tab = 3;
        self.history = None;
        self.message.clear();
        self.doc = Arc::new(t);
        self.refresh();
    }
    pub fn cancel_view(&mut self) {
        if self.live.take().is_some() {
            self.refresh();
        }
    }
    pub fn adjust_view(&mut self, index: usize, cam: [f32; 4], done: bool) {
        let Some((i, frame, _)) = self.camera().filter(|p| p.0 == index) else {
            self.cancel_view();
            self.message = "Gesture crossed a cut. Select the next shot to reframe it.".into();
            return;
        };
        if done {
            self.camera_change(
                i,
                Change::Keyframe {
                    index,
                    frame,
                    camera: Some(cam),
                    radius: None,
                },
                false,
            );
        } else {
            self.live = Some((i, cam));
            self.refresh();
        }
    }
    pub fn zoom_view(&mut self, delta: f32) {
        if delta == 0. || self.live.is_some() {
            return;
        }
        let Some((index, frame, mut cam)) = self.camera() else {
            return;
        };
        let fov = (cam[3] / delta.clamp(-0.5, 0.5).exp()).clamp(35., 175.);
        if cam[3] == fov {
            return;
        }
        cam[3] = fov;
        let merge = self.wheel.is_some_and(|(t, i, f, r)| {
            i == index && f == frame && r == self.doc.revision && t.elapsed().as_millis() < 320
        });
        let old = self.doc.revision;
        self.camera_change(
            index,
            Change::Keyframe {
                index,
                frame,
                camera: Some(cam),
                radius: None,
            },
            merge,
        );
        if self.doc.revision != old {
            self.wheel = Some((Instant::now(), index, frame, self.doc.revision));
        }
    }
    pub fn jump_key(&mut self, forward: bool) {
        let mut target = None;
        for (index, (part, s)) in self.doc.clips.iter().zip(self.doc.spans()).enumerate() {
            let keys = part.visible_keys();
            let at = |k: &(usize, [f32; 4])| s.start + part.local_frame(k.0, self.doc.fps);
            let pos = keys.partition_point(|k| {
                if forward {
                    at(k) <= self.frame
                } else {
                    at(k) < self.frame
                }
            });
            let visible = |k: &&(usize, [f32; 4])| !part.edit.tracking_at(k.0);
            let key = if forward {
                keys[pos..].iter().find(visible)
            } else {
                keys[..pos].iter().rev().find(visible)
            };
            if let Some(key) = key {
                let f = at(key);
                if target.is_none_or(|(_, best)| f.abs_diff(self.frame) < self.frame.abs_diff(best))
                {
                    target = Some((index, f));
                }
            }
        }
        if let Some((i, f)) = target {
            self.index = i;
            self.tab = 3;
            self.seek(f);
        } else {
            self.message = "No more camera keys in this direction".into();
        }
    }
    pub fn jump_shot(&mut self, forward: bool) {
        let spans = self.doc.spans();
        let i = if forward {
            spans.partition_point(|s| s.start <= self.frame)
        } else {
            spans
                .partition_point(|s| s.start < self.frame)
                .saturating_sub(1)
        };
        if let Some(s) = spans.get(i) {
            self.index = i;
            self.seek(s.start);
        }
    }
    pub fn split(&mut self) {
        if let Some((i, _)) = self.doc.locate(self.frame, self.index) {
            self.index = i;
        }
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
        self.change(Change::AddAudio {
            path,
            settings: Some(rosmo::sequence::AudioSettings {
                start: Some(self.frame as f64 / self.doc.fps),
                ..Default::default()
            }),
        });
        self.tab = 1;
    }
}
impl State {
    pub fn track_shot(&mut self, bounds: [f32; 4]) {
        let st = &mut self.studio;
        if !st.selecting || self.job.is_some() {
            return;
        }
        let tool = st.track_tool;
        let search = st.search;
        st.cancel_selection();
        let (old, index, frame) = (st.doc.clone(), st.index, st.frame);
        let Some(part) = old.clips.get(index) else {
            return;
        };
        let range = old
            .track_seed(index, frame)
            .and_then(|seed| tool.range(&part.edit, part.start..part.end, seed));
        let range = match range {
            Ok(r) => r,
            Err(e) => {
                st.message = e.to_string();
                return;
            }
        };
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
        let tx = self.tx.clone();
        let model = self.model.clone().filter(|_| self.assisted);
        st.message = if matches!(tool, crate::track::Tool::Pin(_)) {
            "Adjusting subject…"
        } else if model.is_some() {
            "Tracking shot with local AI…"
        } else {
            "Tracking shot…"
        }
        .into();
        thread::spawn(move || {
            let mut t = Box::new((*old).clone());
            let result = t
                .track_with(
                    index,
                    frame,
                    tool,
                    crate::track::Selection {
                        bounds,
                        model,
                        search,
                    },
                    |i| {
                        !stop.load(Ordering::Relaxed)
                            && (!i.is_multiple_of(4) || tx.send(Event::Progress(i)).is_ok())
                    },
                )
                .map(|_| t);
            let _ = tx.send(Event::ShotTrack(old, index, tool, result));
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
    pub fn workspace(&mut self, on: bool) {
        self.markers = Default::default();
        self.studio.cancel_selection();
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

#[test]
#[ignore = "Requires ROSMO_TEST_CLIP"]
fn live_camera_edits_survive_playback_and_undo() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = std::env::var_os("ROSMO_TEST_CLIP").unwrap();
    let clip = Clip::load(path.as_ref())?;
    let mut st = Studio::new(dir.path().to_owned(), true);
    let mut t = Timeline::default();
    t.insert(0, crate::agent::segment(&clip, Edit::new(clip.frames)))?;
    t.change(Change::Split {
        index: 0,
        frame: 15,
    })?;
    st.commit(t, 0, false)?;
    st.preview_transition();
    assert!(st.playing.is_some());
    assert_eq!(st.audition.unwrap().1, 15);
    st.seek(0);
    assert!(st.audition.is_none() && st.playing.is_none());
    st.toggle();
    let clock = st.playing;
    let cam = [30., -15., 0., 88.];
    st.adjust_view(0, cam, false);
    assert_eq!(st.camera().unwrap().2, cam);
    assert!(st.doc.clips[0].edit.keys.is_empty());
    st.frame = 4;
    st.adjust_view(0, cam, true);
    assert_eq!(st.playing, clock);
    assert_eq!(st.doc.clips[0].visible_keys(), [(4, cam)]);
    st.zoom_view(0.15);
    assert_eq!(st.playing, clock);
    assert!(st.camera().unwrap().2[3] < 88.);
    st.restore(false);
    assert_eq!(st.frame, 4);
    assert_eq!(st.camera().unwrap().2, cam);
    st.adjust_view(0, cam, false);
    st.frame = 16;
    st.adjust_view(0, cam, true);
    assert!(st.live.is_none());
    assert!(st.doc.clips[1].edit.keys.is_empty());
    assert!(st.ready);
    drop(st);
    Ok(())
}
