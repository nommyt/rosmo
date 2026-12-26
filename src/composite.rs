//! Preview and export decode only the active clips and share transition math.
use crate::{
    audio,
    color::Lut,
    edit::Edit,
    gpu::{self, VideoSlot},
    media::{self, Clip, Decoder, Delivery, Process},
    sequence::{Kind, Segment, Settings, Span, Timeline},
};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use std::{
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
};

struct Reader {
    index: usize,
    clip: Arc<Clip>,
    // A matching pair of shots has two independent cameras and grades
    // but a single physical frame. Access ends before the next submission.
    decoder: Arc<Mutex<Decoder>>,
    lut: Option<Arc<Lut>>,
    edit: Edit,
    shown: Option<(usize, [f32; 4])>,
}
// Reuse immutable calibration, luma sampling plans and LUTs from active
// readers only. Each seek still gets its own decoder and motion history.
struct Inputs {
    clip: Option<Arc<Clip>>,
    lut: Option<Arc<Lut>>,
}
impl Inputs {
    fn reuse(readers: &[Reader], part: &Segment) -> Self {
        Self {
            clip: readers
                .iter()
                .find(|r| r.clip.path == part.source)
                .map(|r| r.clip.clone()),
            lut: readers
                .iter()
                .find(|r| r.edit.lut == part.edit.lut)
                .and_then(|r| r.lut.clone()),
        }
    }
}
impl Reader {
    fn new(
        index: usize,
        part: &Segment,
        f: usize,
        output: Settings,
        deep: bool,
        rate: f64,
        inputs: Inputs,
    ) -> Result<Self> {
        let c = match inputs.clip {
            Some(c) => c,
            None => Clip::load(&part.source)
                .with_context(|| format!("Open {}", part.source.display()))?,
        };
        ensure!(
            part.frames == c.frames && (c.fps - part.fps).abs() < 0.001,
            "Source changed since insertion"
        );
        let decoder = Arc::new(Mutex::new(Decoder::sequence(&c, f, deep, part, rate)?));
        Self::projection(index, part, output, c, decoder, inputs.lut)
    }
    fn projection(
        index: usize,
        part: &Segment,
        output: Settings,
        c: Arc<Clip>,
        decoder: Arc<Mutex<Decoder>>,
        cached: Option<Arc<Lut>>,
    ) -> Result<Self> {
        let mut edit = (*part.edit).clone();
        output.apply(&mut edit);
        let lut = match cached {
            Some(lut) => Some(lut),
            None => edit.lut.as_deref().map(Lut::read).transpose()?,
        };
        Ok(Self {
            index,
            shown: None,
            decoder,
            clip: c,
            lut,
            edit,
        })
    }
}
#[derive(Default)]
pub struct Mixer {
    captions: crate::captions::Cache,
    readers: Vec<Reader>,
    live: Option<(usize, [f32; 4])>,
    next: Option<(usize, std::thread::JoinHandle<Result<Reader>>)>,
    previous: Option<usize>,
    deep: bool,
    overlap: Option<Box<VideoSlot>>,
}
impl Mixer {
    /// A camera or audio change does not invalidate the decoded image.
    /// Replace the projection settings independently of the video reader.
    pub fn update(&mut self, old: &Timeline, new: &Timeline) {
        self.next = None;
        self.previous = None;
        // Retiming or trimming can separate formerly identical clocks.
        if self.readers.len() == 2
            && Arc::ptr_eq(&self.readers[0].decoder, &self.readers[1].decoder)
        {
            let i = self.readers[0].index.min(self.readers[1].index);
            if new
                .clips
                .get(i + 1)
                .is_none_or(|b| !new.clips[i].shares_overlap(b, new.fps))
            {
                self.readers.retain(|r| r.index == i);
            }
        }
        self.readers.retain_mut(|r| {
            let Some((a, b)) = old.clips.get(r.index).zip(new.clips.get(r.index)) else {
                return false;
            };
            if a.source != b.source
                || a.frames != b.frames
                || a.fps != b.fps
                || a.stride(old.fps) != b.stride(new.fps)
                || a.edit.lut != b.edit.lut
            {
                return false;
            }
            if !Arc::ptr_eq(&a.edit, &b.edit) || old.output.format != new.output.format {
                r.edit.clone_from(&b.edit);
                new.output.apply(&mut r.edit);
            }
            true
        });
    }
    fn reader(&mut self, t: &Timeline, i: usize, f: usize) -> Result<(Reader, usize)> {
        let part = &t.clips[i];
        let local = f;
        let f = part.source_frame(local, t.fps);
        let mut r = if let Some(n) = self.readers.iter().position(|r| r.index == i) {
            self.readers.remove(n)
        } else if self.next.as_ref().is_some_and(|(index, _)| *index == i) {
            self.next
                .take()
                .unwrap()
                .1
                .join()
                .map_err(|_| anyhow::anyhow!("Clip preparation failed"))??
        } else if let Some(other) = self.readers.iter().find(|r| {
            let a = i.min(r.index);
            i.abs_diff(r.index) == 1 && t.clips[a].shares_overlap(&t.clips[a + 1], t.fps)
        }) {
            Reader::projection(
                i,
                part,
                t.output,
                other.clip.clone(),
                other.decoder.clone(),
                Inputs::reuse(&self.readers, part).lut,
            )?
        } else {
            Reader::new(
                i,
                part,
                f,
                t.output,
                self.deep,
                t.fps,
                Inputs::reuse(&self.readers, part),
            )?
        };
        {
            let mut d = r.decoder.lock().unwrap();
            if !d.can_display(f) {
                *d = Decoder::sequence(&r.clip, f, self.deep, part, t.fps)?;
            }
        }
        r.edit.transition = t.camera_transition(i, local);
        Ok((r, f))
    }
    // The invisible side of a transition still contributes temporal seam history.
    // Advance its decoder and flow without a frame upload, projection or grade.
    fn warm(&mut self, t: &Timeline, i: usize, local: usize) -> Result<()> {
        let (mut r, f) = self.reader(t, i, local)?;
        let mut decoder = r.decoder.lock().unwrap();
        let (frame, history) = decoder.display_source(f)?;
        history.at(frame, &r.clip.rig, f, r.edit.flow);
        drop(decoder);
        // Review manifests include both cameras throughout an overlap,
        // even when one side currently contributes zero pixels.
        if !self.deep {
            let camera = if let Some((_, cam)) = self.live.filter(|l| l.0 == i) {
                r.edit.effected(f, r.edit.with_bank(&r.clip.rig, f, cam))
            } else {
                r.edit.framed(&r.clip.rig, f)
            };
            r.shown = Some((f, camera));
        }
        self.readers.push(r);
        Ok(())
    }
    fn render(
        &mut self,
        t: &Timeline,
        i: usize,
        f: usize,
        dims: (usize, usize),
        slot: Option<VideoSlot>,
    ) -> Result<Delivery> {
        let (mut r, f) = self.reader(t, i, f)?;
        let result = if let Some(mut slot) = slot {
            let d = &mut *r.decoder.lock().unwrap();
            d.advance(f)?;
            let flow = crate::gpu::prepare_flow(
                &mut d.motion,
                &d.frame,
                &r.clip.rig,
                f,
                r.edit.flow,
                Some(&mut slot),
            );
            let job = slot
                .submit(&crate::video::Render {
                    frame: &d.frame,
                    rig: &r.clip.rig,
                    f,
                    e: &r.edit,
                    lut: r.lut.as_deref(),
                    dims,
                    flow,
                })
                .context(PackedError)?;
            Delivery::Gpu(Box::new(job))
        } else {
            // The worker owns this reader. Swap out the path for a live
            // drag without cloning the timeline or its key arrays per tick.
            let saved = self.live.filter(|l| l.0 == i).map(|(_, camera)| {
                let camera = r.edit.with_bank(&r.clip.rig, f, camera);
                (
                    std::mem::replace(&mut r.edit.camera, camera),
                    std::mem::take(&mut r.edit.keys),
                    std::mem::take(&mut r.edit.bank),
                )
            });
            let pixels =
                r.decoder
                    .lock()
                    .unwrap()
                    .display(&r.clip, f, &r.edit, r.lut.as_deref(), dims)?;
            r.shown = Some((f, r.edit.framed(&r.clip.rig, f)));
            if let Some((camera, keys, bank)) = saved {
                r.edit.bank = bank;
                r.edit.camera = camera;
                r.edit.keys = keys;
            }
            Delivery::Bytes(pixels, None)
        };
        self.readers.push(r);
        Ok(result)
    }
    /// Use the camera from the submitted preview, including live edits.
    pub fn shown_camera(&self, index: usize, f: usize) -> Option<[f32; 4]> {
        self.readers
            .iter()
            .find(|r| r.index == index)?
            .shown
            .filter(|(frame, _)| *frame == f)
            .map(|(_, cam)| cam)
    }
    pub fn tracking_box(&self, index: usize, f: usize) -> Option<[f32; 4]> {
        let edit = &self.readers.iter().find(|r| r.index == index)?.edit;
        edit.subject_at(f)?
            .overlay_at(edit, f, self.shown_camera(index, f)?)
    }
    pub fn preview(
        &mut self,
        t: &Timeline,
        f: usize,
        dims: (usize, usize),
        live: Option<(usize, [f32; 4])>,
    ) -> Result<Vec<u8>> {
        self.live = live;
        let result = self.frame(t, f, dims);
        self.live = None;
        result
    }
    pub fn frame(&mut self, t: &Timeline, f: usize, dims: (usize, usize)) -> Result<Vec<u8>> {
        let (Delivery::Bytes(mut bytes, _), _) = self.compose(t, &t.spans(), f, dims, None)? else {
            unreachable!()
        };
        self.captions.paint(t, f, dims, &mut bytes, self.deep)?;
        Ok(bytes)
    }
    fn compose(
        &mut self,
        t: &Timeline,
        spans: &[Span],
        f: usize,
        dims: (usize, usize),
        slot: Option<VideoSlot>,
    ) -> Result<(Delivery, usize)> {
        let i = spans.partition_point(|s| s.end <= f);
        ensure!(i < spans.len(), "Frame outside timeline");
        let incoming = spans.get(i + 1).filter(|next| next.start <= f);
        // A short forward cut can keep the decoder, buffered source frames,
        // and seam history. Refresh only the outgoing camera/grade snapshot.
        if i > 0
            && t.clips[i - 1].stream_into(&t.clips[i], t.fps)
            && let Some(r) = self.readers.iter_mut().find(|r| r.index == i - 1)
        {
            let part = &t.clips[i];
            if r.edit.lut != part.edit.lut {
                r.lut = part.edit.lut.as_deref().map(Lut::read).transpose()?;
            }
            r.index = i;
            if !Arc::ptr_eq(&t.clips[i - 1].edit, &part.edit) {
                r.edit.clone_from(&part.edit);
                t.output.apply(&mut r.edit);
            }
        }
        self.readers
            .retain(|r| r.index == i || (r.index == i + 1 && incoming.is_some()));
        // During sequential playback, start the next seek before the join.
        // A scrub does not launch speculative decodes.
        if self
            .next
            .as_ref()
            .is_some_and(|(n, _)| *n < i || *n > i + 1)
        {
            self.next = None;
        }
        if let Some(p) = spans.get(i + 1)
            && incoming.is_none()
            && !t.clips[i].stream_into(&t.clips[i + 1], t.fps)
            && !t.clips[i].shares_overlap(&t.clips[i + 1], t.fps)
            && self.next.is_none()
            && self.previous.is_some_and(|last| f > last && f - last <= 4)
            && p.start - f <= (t.fps * 1.25).ceil() as usize
        {
            let part = t.clips[i + 1].clone();
            let frame = part.source_frame(0, t.fps);
            let (output, deep, rate) = (t.output, self.deep, t.fps);
            let inputs = Inputs::reuse(&self.readers, &part);
            self.next = Some((
                i + 1,
                std::thread::spawn(move || {
                    let r = Reader::new(i + 1, &part, frame, output, deep, rate, inputs)?;
                    r.decoder.lock().unwrap().advance(frame)?;
                    Ok(r)
                }),
            ));
        }
        self.previous = Some(f);
        let offset = f - spans[i].start;
        let Some(next) = incoming else {
            self.overlap = None;
            let first = self.render(t, i, offset, dims, slot)?;
            let mut count = 1;
            if self.deep {
                let part = &t.clips[i];
                let limit = spans[i].end - part.join.frames;
                let source = part.source_frame(offset, t.fps);
                while f + count < limit && part.source_frame(offset + count, t.fps) == source {
                    count += 1;
                }
            }
            return Ok((first, count));
        };
        let local = f - next.start;
        let join = t.clips[i].join;
        let mix = join.mix(local);
        let dip = matches!(join.kind, Kind::Dip | Kind::DipWhite);
        if dip || mix == 0. || mix == 1. {
            let (visible, hidden) = if mix <= 0.5 {
                ((i, offset), (i + 1, local))
            } else {
                ((i + 1, local), (i, offset))
            };
            let image = self.render(t, visible.0, visible.1, dims, slot)?;
            self.warm(t, hidden.0, hidden.1)?;
            if !dip {
                return Ok((image, 1));
            }
            let gain = (2. * mix - 1.).abs();
            let white = join.kind == Kind::DipWhite;
            let (mut pixels, slot) = match image {
                Delivery::Bytes(bytes, _) => (bytes, None),
                Delivery::Gpu(job) => {
                    let mut bytes = Vec::new();
                    let slot = job.consume(|v| {
                        bytes.extend_from_slice(v);
                        Ok(())
                    })?;
                    (bytes, Some(Box::new(slot)))
                }
            };
            fade(
                &mut pixels,
                dims,
                slot.as_ref().map(|_| t.output.hevc),
                self.deep,
                gain,
                white,
            );
            return Ok((Delivery::Bytes(pixels, slot), 1));
        }
        let first = self.render(t, i, offset, dims, slot)?;
        let frame = match first {
            Delivery::Bytes(mut a, _) => {
                let Delivery::Bytes(b, _) = self.render(t, i + 1, local, dims, None)? else {
                    unreachable!()
                };
                blend(&mut a, &b, dims.0, self.deep, join.kind, mix);
                Delivery::Bytes(a, None)
            }
            Delivery::Gpu(job) => {
                // Submit both sides before waiting on readback. The extra
                // slot lives only for the duration of this overlap.
                let incoming = self.overlap.take().map_or_else(VideoSlot::empty, |b| *b);
                let Delivery::Gpu(right) = self.render(t, i + 1, local, dims, Some(incoming))?
                else {
                    unreachable!()
                };
                let mut a = vec![];
                let slot = job.consume(|data| {
                    a.extend_from_slice(data);
                    Ok(())
                })?;
                self.overlap = Some(Box::new(right.consume(|b| {
                    blend_video(&mut a, b, dims, t.output.hevc, join.kind, mix);
                    Ok(())
                })?));
                Delivery::Bytes(a, Some(Box::new(slot)))
            }
        };
        Ok((frame, 1))
    }
}
#[derive(Debug)]
struct PackedError;
impl std::fmt::Display for PackedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Unsupported packed GPU input")
    }
}
fn weights(kind: Kind, mix: f32) -> (f32, f32) {
    if matches!(kind, Kind::Dip | Kind::DipWhite) {
        ((1. - 2. * mix).max(0.), (2. * mix - 1.).max(0.))
    } else {
        (1. - mix, mix)
    }
}
// Run once per scanline. For 4:2:0, work on pairs and use the same
// mask for both luma rows and their interleaved chroma row. Sliding uses
// an in-place move, without a second full-size scratch image.
fn spatial(
    row: &mut [u8],
    right: &[u8],
    unit: usize,
    y: f32,
    aspect: f32,
    kind: Kind,
    mix: f32,
) -> bool {
    let width = row.len() / unit;
    let edge = |t: f32| (t.clamp(0., 1.) * width as f32).round() as usize * unit;
    let n = edge(mix);
    let len = row.len();
    let span = match kind {
        Kind::Wipe => 0..n,
        Kind::WipeRight => len - n..len,
        Kind::WipeDown => 0..if y < mix { len } else { 0 },
        Kind::Diagonal => 0..edge(mix * 2. - y),
        Kind::Split => edge(0.5 - 0.5 * mix)..edge(0.5 + 0.5 * mix),
        Kind::Iris => {
            // Radius relative to half the width. The farthest corner
            // is included on the last frame, even for vertical output.
            let r2 = mix * mix * (1. + aspect * aspect);
            let dy = (2. * y - 1.) * aspect;
            let d = 0.5 * (r2 - dy * dy).max(0.).sqrt();
            edge(0.5 - d)..edge(0.5 + d)
        }
        Kind::SlideLeft => {
            row.copy_within(n.., 0);
            row[len - n..].copy_from_slice(&right[..n]);
            return true;
        }
        Kind::SlideRight => {
            row.copy_within(..len - n, n);
            row[..n].copy_from_slice(&right[len - n..]);
            return true;
        }
        _ => return false,
    };
    row[span.clone()].copy_from_slice(&right[span]);
    true
}
// Fade a single projected image in its native color range. A packed
// frame uses limited-range Y and neutral chroma. Preview retains alpha.
fn fade(
    data: &mut [u8],
    (w, h): (usize, usize),
    packed: Option<bool>,
    deep: bool,
    gain: f32,
    white: bool,
) {
    let stride = match packed {
        Some(true) => 2,
        Some(false) => 1,
        None if deep => 6,
        None => 4,
    };
    data.par_chunks_exact_mut(w * stride)
        .enumerate()
        .for_each(|(row, line)| {
            let neutral = match packed {
                Some(_) if row >= h => 128.,
                Some(_) if white => 235.,
                Some(_) => 16.,
                None if !white => 0.,
                None if deep => 65535.,
                None => 255.,
            };
            let base = (1. - gain) * neutral;
            match stride {
                1 => {
                    for p in line {
                        *p = (*p as f32 * gain + base + 0.5) as u8
                    }
                }
                4 => {
                    for pixel in line.as_chunks_mut::<4>().0 {
                        for p in &mut pixel[..3] {
                            *p = (*p as f32 * gain + base + 0.5) as u8
                        }
                    }
                }
                _ => {
                    let shift = if stride == 2 { 6 } else { 0 };
                    let pedestal = if stride == 2 { 4. * base } else { base };
                    for p in line.as_chunks_mut::<2>().0 {
                        let v = (u16::from_le_bytes(*p) >> shift) as f32 * gain + pedestal;
                        *p = (((v + 0.5) as u16) << shift).to_le_bytes();
                    }
                }
            }
        })
}

fn blend_video(a: &mut [u8], b: &[u8], (w, h): (usize, usize), hevc: bool, kind: Kind, mix: f32) {
    let stride = if hevc { 2 } else { 1 };
    let (x, y) = weights(kind, mix);
    a.par_chunks_exact_mut(w * stride)
        .zip(b.par_chunks_exact(w * stride))
        .enumerate()
        .for_each(|(row, (left, right))| {
            let line = if row < h { row / 2 } else { row - h };
            if spatial(
                left,
                right,
                2 * stride,
                (line * 2 + 1) as f32 / h as f32,
                h as f32 / w as f32,
                kind,
                mix,
            ) {
                return;
            }
            let neutral = if row >= h {
                128.
            } else if kind == Kind::DipWhite {
                235.
            } else {
                16.
            };
            let black = (1. - x - y) * neutral;
            if hevc {
                for (p, q) in left
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip(right.as_chunks::<2>().0)
                {
                    let v = (u16::from_le_bytes(*p) >> 6) as f32 * x
                        + (u16::from_le_bytes(*q) >> 6) as f32 * y
                        + black * 4.;
                    *p = (((v + 0.5) as u16) << 6).to_le_bytes();
                }
            } else {
                for (p, &q) in left.iter_mut().zip(right) {
                    *p = (*p as f32 * x + q as f32 * y + black + 0.5) as u8;
                }
            }
        });
}
fn blend(a: &mut [u8], b: &[u8], w: usize, deep: bool, kind: Kind, mix: f32) {
    let stride = if deep { 6 } else { 4 };
    let h = a.len() / (w * stride);
    let (x, y) = weights(kind, mix);
    let white = if kind == Kind::DipWhite {
        1. - x - y
    } else {
        0.
    };
    a.par_chunks_exact_mut(w * stride)
        .zip(b.par_chunks_exact(w * stride))
        .enumerate()
        .for_each(|(line, (row, right))| {
            if spatial(
                row,
                right,
                stride,
                (line as f32 + 0.5) / h as f32,
                h as f32 / w as f32,
                kind,
                mix,
            ) {
                return;
            }
            if deep {
                for (p, q) in row
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip(right.as_chunks::<2>().0)
                {
                    let z = u16::from_le_bytes(*p) as f32 * x
                        + u16::from_le_bytes(*q) as f32 * y
                        + white * 65535.;
                    *p = ((z + 0.5) as u16).to_le_bytes();
                }
            } else {
                for (p, q) in row
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(right.as_chunks::<4>().0)
                {
                    for j in 0..3 {
                        p[j] = (p[j] as f32 * x + q[j] as f32 * y + white * 255. + 0.5) as u8;
                    }
                }
            }
        })
}
struct AudioPart<'a> {
    path: &'a Path,
    offset: f64,
    start: f64,
    duration: f64,
    speed: f64,
    gain: f64,
    fade_in: f64,
    fade_out: f64,
}
impl Timeline {
    fn audio_graph(
        &self,
        cmd: &mut Command,
        preview: Option<usize>,
        worker: &mut Option<audio::ramp::Worker>,
    ) -> Result<bool> {
        let mut filters = vec![];
        let mut inputs = String::new();
        let mut n = 0;
        let base = if preview.is_some() { 0 } else { 1 };
        let secs = |f: usize| f as f64 / self.fps;
        let from = secs(preview.unwrap_or(0));
        let end = secs(self.total());
        let mut add = |a: AudioPart<'_>| -> Result<()> {
            let skip = (from - a.start).max(0.);
            let take = (a.duration - skip).min(end - a.start - skip);
            if take <= 0. || a.gain <= 0. {
                return Ok(());
            }
            ensure!(a.path.is_file(), "Missing audio file {}", a.path.display());
            cmd.args([
                "-ss",
                &(a.offset + skip * a.speed).to_string(),
                "-t",
                &(take * a.speed).to_string(),
                "-i",
            ])
            .arg(a.path);
            let delay = ((a.start - from).max(0.) * 48000.).round() as u64;
            // Keep each WSOLA pass within the pitch-preserving range.
            let mut tempo = String::new();
            let mut rate = a.speed;
            while rate != 1. {
                let step = rate.clamp(0.5, 2.);
                tempo += &format!("atempo={step},");
                rate /= step;
            }
            if a.speed != 1. {
                tempo += &format!("atrim=duration={take},");
            }
            let mut chain = format!(
                "[{}:a:0]aresample=48000,aformat=channel_layouts=stereo,{tempo}asetpts=PTS-STARTPTS+{skip}/TB,volume={}",
                base + n,
                a.gain / 100.
            );
            if a.fade_in > 0. {
                chain += &format!(",afade=t=in:d={}", a.fade_in);
            }
            if a.fade_out > 0. {
                chain += &format!(
                    ",afade=t=out:st={}:d={}",
                    (a.duration - a.fade_out).max(0.),
                    a.fade_out
                );
            }
            filters.push(format!(
                "{chain},asetpts=PTS-STARTPTS,adelay={delay}S:all=1[m{n}]"
            ));
            inputs += &format!("[m{n}]");
            n += 1;
            Ok(())
        };
        let mut ramps = vec![];
        let samples = |frames: usize| (secs(frames) * 48000.).round() as usize;
        let begin = samples(preview.unwrap_or(0));
        let mut previous = 0;
        // Avoid reopening the same audio stream for every blade cut.
        // Continuous tempo processing also prevents resets at split points.
        let spans = self.spans();
        let mut i = 0;
        while i < self.clips.len() {
            let c = &self.clips[i];
            let start = spans[i].start;
            while let Some(next) = self.clips.get(i + 1)
                && self.clips[i].continues_into(next)
                && c.volume == next.volume
                && c.has_audio == next.has_audio
            {
                i += 1;
            }
            let end = spans[i].end;
            let outgoing = self.clips[i].join.frames;
            i += 1;
            if c.volume > 0. && !c.curve.is_empty() && samples(end) > begin {
                let mut part = c.clone();
                part.end = self.clips[i - 1].end;
                ramps.push(audio::ramp::Shot {
                    part,
                    offset: 0.,
                    start: samples(start),
                    end: samples(end),
                    fade_in: samples(previous),
                    fade_out: samples(outgoing),
                });
            } else if c.volume > 0. {
                add(AudioPart {
                    path: &c.source,
                    offset: c.start as f64 / c.fps,
                    start: secs(start),
                    duration: secs(end - start),
                    speed: c.speed,
                    gain: c.volume as f64,
                    fade_in: secs(previous),
                    fade_out: secs(outgoing),
                })?;
            }
            previous = outgoing;
        }
        for m in self.audio_layers().filter(|m| m.audible(from, end)) {
            if let Some((part, offset)) = m.ramp_window() {
                let sr = |t: f64| (t * 48000.).round() as usize;
                ramps.push(audio::ramp::Shot {
                    part,
                    offset,
                    start: sr(m.start),
                    end: sr(m.start + m.duration),
                    fade_in: sr(m.fade_in),
                    fade_out: sr(m.fade_out),
                });
                continue;
            }
            add(AudioPart {
                path: &m.path,
                offset: m.offset * m.rate(),
                start: m.start,
                duration: m.duration,
                speed: m.rate(),
                gain: m.volume,
                fade_in: m.fade_in,
                fade_out: m.fade_out,
            })?;
        }
        if !ramps.is_empty() {
            *worker = Some(audio::ramp::connect(
                cmd,
                ramps,
                begin,
                samples(self.total()),
            )?);
            inputs += &format!("[{}:a:0]", base + n);
            n += 1;
        }
        if preview.is_none() {
            cmd.args(["-map", "0:v:0"]);
        }
        if n == 0 {
            return Ok(false);
        }
        filters.push(audio::finish_mix(&inputs, n, end - from));
        cmd.args([
            "-filter_complex",
            &filters.join(";"),
            "-map",
            "[mix]",
            "-ac",
            "2",
            "-ar",
            "48000",
        ]);
        Ok(true)
    }
    pub fn listen(&self, from: usize) -> Result<Vec<Process>> {
        let mut cmd = media::tool("ffmpeg");
        cmd.args(["-v", "error", "-nostdin"]);
        if self.audio_graph(&mut cmd, Some(from), &mut None)? {
            audio::play(cmd)
        } else {
            Ok(vec![])
        }
    }
    pub fn still(&self, f: usize, out: &Path) -> Result<()> {
        self.validate()?;
        let dims = self.output.edit().dimensions(false);
        let mut mixer = Mixer {
            deep: true,
            ..Default::default()
        };
        let mut bytes = mixer.frame(self, f, dims)?;
        for ch in bytes.as_chunks_mut::<2>().0 {
            ch.swap(0, 1);
        }
        media::write_png(out, dims.0, dims.1, &bytes, true)
    }
    pub fn export(&self, path: &Path, mut progress: impl FnMut(usize) -> bool) -> Result<()> {
        self.validate()?;
        let e = self.output.edit();
        let packed = gpu::can_encode(0, e.dimensions(false), e.hevc, None);
        match self.encode(path, &mut progress, packed) {
            Err(e) if packed && e.is::<PackedError>() => {
                eprintln!("rosmo: {e:#}. Retrying sequence with RGB.");
                self.encode(path, &mut progress, false)
            }
            result => result,
        }
    }
    fn encode(
        &self,
        path: &Path,
        progress: &mut impl FnMut(usize) -> bool,
        packed: bool,
    ) -> Result<()> {
        let total = self.total();
        ensure!(total > 0, "Add a clip before exporting");
        ensure!(!path.exists(), "Output already exists");
        let temp = tempfile::Builder::new().suffix(".mp4").tempfile_in(
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )?;
        let e = self.output.edit();
        let dims = e.dimensions(false);
        let mut worker = None;
        let enc = media::encoder(&e, false, packed, &self.fps.to_string(), self.fps, |cmd| {
            self.audio_graph(cmd, None, &mut worker)
        })?;
        let (mut process, input) = media::start_encoder(enc, temp.path())?;
        let mut mixer = Mixer {
            deep: true,
            ..Default::default()
        };
        let spans = self.spans();
        media::pump(
            input,
            packed,
            total,
            crate::captions::Writer::new(self, dims, packed),
            |f, slot| {
                ensure!(progress(f), "Export canceled");
                mixer.compose(self, &spans, f, dims, slot)
            },
        )?;
        ensure!(process.0.wait()?.success(), "FFmpeg sequence export failed");
        if let Some(handle) = worker {
            handle
                .join()
                .map_err(|_| anyhow::anyhow!("Curve audio thread failed"))??;
        }
        ensure!(progress(total), "Export canceled");
        if e.format == 3 {
            media::tag_panorama(temp.as_file())?;
        }
        temp.persist_noclobber(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packed_black_and_chroma_aligned_wipe() {
        for hevc in [true, false] {
            let encode = |y: u8, uv: u8| {
                let data = [y, y, y, y, y, y, y, y, uv, uv, uv, uv];
                if hevc {
                    data.into_iter()
                        .flat_map(|v| ((v as u16) << 8).to_le_bytes())
                        .collect::<Vec<_>>()
                } else {
                    data.to_vec()
                }
            };
            let b = encode(200, 164);
            let mut a = encode(60, 92);
            blend_video(&mut a, &b, (4, 2), hevc, Kind::Dissolve, 0.5);
            assert_eq!(a, encode(130, 128));
            blend_video(&mut a, &b, (4, 2), hevc, Kind::Dip, 0.5);
            assert_eq!(a, encode(16, 128));
            blend_video(&mut a, &b, (4, 2), hevc, Kind::Wipe, 0.3);
            let stride = if hevc { 2 } else { 1 };
            for ((l, r), black) in a
                .chunks_exact(4 * stride)
                .zip(b.chunks_exact(4 * stride))
                .zip(encode(16, 128).chunks_exact(4 * stride))
            {
                assert_eq!(&l[..2 * stride], &r[..2 * stride]);
                assert_eq!(&l[2 * stride..], &black[2 * stride..]);
            }
        }
    }
}

#[test]
fn transitions_agree_in_rgb_and_subsampled_delivery() {
    for kind in Kind::GRID.into_iter().flatten().filter(|&k| k != Kind::Cut) {
        for mix in [0., 0.25, 0.5, 0.75, 1.] {
            // The RGB reference uses one pixel per 2×2 block. Spatial
            // masks and Cb/Cr pairs must all choose the same input block.
            let mut rgb = [20, 20, 20, 255].repeat(24);
            let next = [200, 200, 200, 255].repeat(24);
            blend(&mut rgb, &next, 6, false, kind, mix);
            let mut deep = vec![20; 24 * 6];
            blend(&mut deep, &[200; 24 * 6], 6, true, kind, mix);
            for hevc in [false, true] {
                let plane = |y: u8, uv: u8| {
                    let bytes = [vec![y; 96], vec![uv; 48]].concat();
                    if hevc {
                        bytes.into_iter().flat_map(|v| [0, v]).collect::<Vec<_>>()
                    } else {
                        bytes
                    }
                };
                let mut left = plane(20, 96);
                blend_video(&mut left, &plane(200, 160), (12, 8), hevc, kind, mix);
                let get = |i| if hevc { left[2 * i + 1] } else { left[i] };
                for k in 0..24 {
                    let y = (k / 6) * 24 + (k % 6) * 2;
                    let uv = 96 + k * 2;
                    let v = rgb[k * 4];
                    assert_eq!(rgb[k * 4 + 3], 255);
                    assert!(deep[k * 6 + 1].abs_diff(v) <= 1);
                    if mix == 0. || mix == 1. {
                        assert_eq!(v, if mix == 0. { 20 } else { 200 });
                    }
                    if kind.camera() || matches!(kind, Kind::Dip | Kind::DipWhite | Kind::Dissolve)
                    {
                        if mix == 0.5 {
                            let (value, luma) = match kind {
                                Kind::Dip => (0, 16),
                                Kind::DipWhite => (255, 235),
                                _ => (110, 110),
                            };
                            assert_eq!(v, value);
                            assert_eq!(get(y), luma);
                            assert_eq!(get(uv), 128);
                        }
                    } else {
                        for j in [0, 1, 12, 13] {
                            assert_eq!(get(y + j), v);
                        }
                        assert_eq!(get(uv), if v == 20 { 96 } else { 160 });
                        assert_eq!(get(uv), get(uv + 1));
                    }
                }
            }
        }
    }
}

#[test]
fn single_image_dips_match_two_image_blending() {
    let dims = (12, 8);
    for (packed, deep, stride) in [
        (Some(true), true, 3),
        (Some(false), true, 0),
        (None, true, 6),
        (None, false, 4),
    ] {
        let n = if stride == 0 { 144 } else { 96 * stride };
        let input = |seed: usize| {
            let mut v: Vec<u8> = (0..n).map(|i| (i * 71 + seed) as u8).collect();
            if packed == Some(true) {
                for b in v.iter_mut().step_by(2) {
                    *b &= 0xc0;
                }
            }
            if !deep {
                for b in v.iter_mut().skip(3).step_by(4) {
                    *b = 255;
                }
            }
            v
        };
        let left = input(1);
        let right = input(83);
        for kind in [Kind::Dip, Kind::DipWhite] {
            for i in 0..=18 {
                let mix = i as f32 / 18.;
                let mut expected = left.clone();
                if let Some(hevc) = packed {
                    blend_video(&mut expected, &right, dims, hevc, kind, mix);
                } else {
                    blend(&mut expected, &right, dims.0, deep, kind, mix);
                }
                let mut result = if mix <= 0.5 {
                    left.clone()
                } else {
                    right.clone()
                };
                fade(
                    &mut result,
                    dims,
                    packed,
                    deep,
                    (2. * mix - 1.).abs(),
                    kind == Kind::DipWhite,
                );
                assert_eq!(result, expected);
            }
        }
    }
}

#[test]
#[ignore = "Requires ROSMO_TEST_CLIP"]
fn matching_overlap_shares_decode_until_the_next_trim() -> Result<()> {
    use crate::sequence::Join;
    let file = std::env::var_os("ROSMO_TEST_CLIP").unwrap();
    let c = Clip::load(file.as_ref())?;
    let mut left = Segment {
        source: c.path.clone(),
        frames: c.frames,
        fps: c.fps,
        speed: 1.,
        curve: vec![],
        start: 0,
        end: 20,
        edit: Edit::new(c.frames).into(),
        has_audio: c.has_audio,
        volume: 100.,
        join: Join {
            kind: Kind::WhipRight,
            frames: 9,
        },
    };
    let mut right = left.clone();
    right.start = 11;
    right.end = 35;
    right.join = Join::default();
    Arc::make_mut(&mut left.edit).camera[1] = -20.;
    let doc = Timeline {
        fps: c.fps,
        clips: vec![left, right],
        ..Default::default()
    };
    doc.validate()?;
    let mut m = Mixer::default();
    let dims = (192, 108);
    for i in [11, 15, 19] {
        m.frame(&doc, i, dims)?;
        assert!(Arc::ptr_eq(&m.readers[0].decoder, &m.readers[1].decoder));
        assert_ne!(
            m.shown_camera(0, i).unwrap()[1],
            m.shown_camera(1, i).unwrap()[1]
        );
    }
    let mut changed = doc.clone();
    changed.clips[1].start += 1;
    m.update(&doc, &changed);
    m.frame(&changed, 15, dims)?;
    assert!(!Arc::ptr_eq(&m.readers[0].decoder, &m.readers[1].decoder));
    assert!(m.shown_camera(1, 16).is_some());
    assert!(Arc::ptr_eq(&m.readers[0].clip, &m.readers[1].clip));
    Ok(())
}
