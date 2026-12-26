use crate::gpu::{Packet, VideoSlot};
use crate::{color::Lut, djmd::Rig, edit::Edit, video::Frame};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, mpsc},
};

pub fn tool(name: &str) -> Command {
    // Finder does not generally inherit the Homebrew path.
    if cfg!(target_os = "macos") {
        for prefix in ["/opt/homebrew/bin", "/usr/local/bin"] {
            let p = Path::new(prefix).join(name);
            if p.is_file() {
                return Command::new(p);
            }
        }
    }
    Command::new(name)
}
fn ffmpeg() -> Command {
    let mut c = tool("ffmpeg");
    c.args(["-v", "error", "-nostdin"]);
    c
}
fn probe(path: &Path) -> Result<Vec<Value>> {
    let out = tool("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "V",
            "-show_entries",
            "stream=width,height,duration,r_frame_rate,avg_frame_rate,start_time,nb_frames,color_range,color_space,chroma_location",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .context("Install FFmpeg with ffprobe")?;
    ensure!(out.status.success(), "Cannot read {}", path.display());
    let mut data: Value = serde_json::from_slice(&out.stdout)?;
    serde_json::from_value(data["streams"].take()).map_err(Into::into)
}
fn duration(v: &Value) -> f64 {
    v["duration"]
        .as_str()
        .unwrap_or("0")
        .parse()
        .unwrap_or_default()
}

pub struct Clip {
    pub path: PathBuf,
    pub proxy: Option<PathBuf>,
    pub frames: usize,
    pub fps: f64,
    pub side: usize,
    rate: String,
    native_709: bool,
    matched_tracks: bool,
    pub has_audio: bool,
    pub rig: Rig,
}
impl Clip {
    pub fn load(path: &Path) -> Result<Arc<Self>> {
        let single = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("mp4") || e.eq_ignore_ascii_case("mov"));
        let candidate = ["LRF", "lrf"]
            .map(|ext| path.with_extension(ext))
            .into_iter()
            .find(|p| !single && p.is_file());
        let (streams, preview, calibration, has_audio) = std::thread::scope(|scope| {
            let lens =
                scope.spawn(|| (!single).then(|| read_rig(candidate.as_deref().unwrap_or(path))));
            let audio = scope.spawn(|| !single || crate::audio::duration(path).is_ok());
            let low = scope.spawn(|| candidate.as_deref().and_then(|p| probe(p).ok()));
            (
                probe(path),
                low.join().unwrap(),
                lens.join().unwrap(),
                audio.join().unwrap(),
            )
        });
        let streams = streams?;
        ensure!(
            streams.len() == if single { 1 } else { 2 },
            "Expected one video stream in MP4/MOV or two in OSV"
        );
        let first = &streams[0];
        let width = first["width"].as_u64().unwrap_or(0) as usize;
        let height = first["height"].as_u64().unwrap_or(0) as usize;
        ensure!(
            (16..=16384).contains(&width) && (16..=8192).contains(&height),
            "Unsupported video dimensions"
        );
        let side = if single {
            height.max(width / 2).min(4096).next_multiple_of(4)
        } else {
            ensure!(
                (500..=8192).contains(&width)
                    && streams
                        .iter()
                        .all(|v| v["width"] == width && v["height"] == width),
                "Unsupported fisheye dimensions"
            );
            width
        };
        let rate = first["r_frame_rate"]
            .as_str()
            .context("Missing frame rate")?
            .to_string();
        let (n, d) = rate.split_once('/').context("Invalid rate")?;
        let fps = n.parse::<f64>()? / d.parse::<f64>()?;
        let secs = duration(first).min(duration(streams.last().unwrap()));
        ensure!(
            (1.0..=240.).contains(&fps) && secs.is_finite() && secs * fps >= 1.,
            "Invalid timing"
        );
        let frames = (fps * secs).round() as usize;
        let proxy = candidate
            .as_ref()
            .filter(|_| {
                preview.as_ref().is_some_and(|s| {
                    s.len() == 1
                        && s[0]["width"] == 2048
                        && s[0]["height"] == 1024
                        && (duration(&s[0]) - secs).abs() < 0.5 / fps
                })
            })
            .cloned();
        let rig = if let Some(calibration) = calibration {
            let mut rig = if candidate.is_some() && (proxy.is_none() || calibration.is_err()) {
                read_rig(path)?
            } else {
                calibration?
            };
            rig.stabilize(fps as f32);
            rig
        } else {
            Rig::single_at_rate(width as f32 / height as f32, fps as f32)
        };
        Ok(Arc::new(Self {
            path: path.into(),
            proxy,
            frames,
            fps,
            has_audio,
            // Only split constant-rate, co-timed DJI tracks. Retain
            // FFmpeg framesync for ambiguous timestamps or unequal lengths.
            matched_tracks: !single
                && streams.iter().all(|v| {
                    v["start_time"] == "0.000000"
                        && v["r_frame_rate"] == rate
                        && v["avg_frame_rate"] == rate
                        && duration(v) == secs
                        && v["nb_frames"]
                            .as_str()
                            .and_then(|s| s.parse::<usize>().ok())
                            == Some(frames)
                }),
            native_709: (!single || (width == 2 * side && height == side))
                && side.is_multiple_of(4)
                && streams.iter().all(|v| {
                    v["color_range"] == "tv"
                        && v["color_space"] == "bt709"
                        && v["chroma_location"] == "left"
                }),
            rate,
            side,
            rig,
        }))
    }
    pub fn seconds(&self, f: usize) -> f64 {
        f as f64 / self.fps
    }
    pub fn preview_path(&self) -> &Path {
        self.proxy.as_deref().unwrap_or(&self.path)
    }
}
fn metadata_track(path: &Path) -> Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut packets = Vec::new();
    let mut overflow = false;
    telemetry_parser::util::get_metadata_track_samples(
        &mut file,
        len,
        true,
        |_, data, _, _| {
            if packets.len().saturating_add(data.len()) <= 128_000_000 {
                packets.extend_from_slice(data);
            } else {
                overflow = true;
            }
        },
        Default::default(),
    )?;
    ensure!(
        !overflow && !packets.is_empty(),
        "Missing or oversized DJI metadata track"
    );
    Ok(packets)
}
fn read_rig(path: &Path) -> Result<Rig> {
    // Seek to the DJMD samples directly, particularly when no proxy is
    // available. FFmpeg also understands some atypical container layouts.
    if let Ok(rig) = metadata_track(path).and_then(|bytes| Rig::parse(&bytes)) {
        return Ok(rig);
    }
    read_rig_ffmpeg(path)
}
fn read_rig_ffmpeg(path: &Path) -> Result<Rig> {
    let out = ffmpeg()
        .arg("-i")
        .arg(path)
        .args(["-map", "0:d:0", "-c", "copy", "-f", "data", "pipe:1"])
        .output()?;
    ensure!(out.status.success(), "Cannot read DJI metadata");
    Rig::parse(&out.stdout)
}

pub struct Process(pub Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
// A single original lens feeds 27 MB per frame to the renderer.
// An anonymous socket pair gives FFmpeg room to keep writing while the
// reader is running on another core. Keep the ordinary pipe as a fallback.
#[cfg(unix)]
fn frame_stream() -> Option<(File, File)> {
    use rustix::net::sockopt::{set_socket_recv_buffer_size, set_socket_send_buffer_size};
    use std::os::{fd::OwnedFd, unix::net::UnixStream};
    if std::env::var_os("ROSMO_PIPES").is_some() {
        return None;
    }
    let (rx, tx) = UnixStream::pair().ok()?;
    set_socket_recv_buffer_size(&rx, 256 * 1024).ok()?;
    set_socket_send_buffer_size(&tx, 256 * 1024).ok()?;
    Some((OwnedFd::from(rx).into(), OwnedFd::from(tx).into()))
}

pub(crate) fn start_encoder(
    mut command: Command,
    path: &Path,
) -> Result<(Process, Box<dyn Write + Send>)> {
    command.arg(path);
    #[cfg(unix)]
    if let Some((rx, tx)) = frame_stream() {
        let child = Process(command.stdin(rx).spawn()?);
        return Ok((child, Box::new(tx)));
    }
    let mut child = Process(command.stdin(Stdio::piped()).spawn()?);
    let input = child.0.stdin.take().unwrap();
    Ok((child, Box::new(input)))
}

// Reusable frame slots. A blocked writer exits when its receiver
// goes away. Dropping Process interrupts a pending read on a seek.
struct Prefetch {
    ready: mpsc::Receiver<std::io::Result<Vec<u8>>>,
    spare: mpsc::SyncSender<Vec<u8>>,
}
impl Prefetch {
    fn start(mut pipe: impl Read + Send + 'static, bytes: usize, ahead: bool) -> Self {
        let (send, ready) = mpsc::sync_channel(1);
        let (spare, slots) = mpsc::sync_channel(1 + usize::from(ahead));
        if ahead {
            // Keep both lens readers busy even when the other stream
            // is late or the renderer is waiting for the previous fence.
            spare.send(vec![0; bytes]).unwrap();
        }
        std::thread::spawn(move || {
            let mut data = vec![0; bytes];
            loop {
                if let Err(err) = pipe.read_exact(&mut data) {
                    let _ = send.send(Err(err));
                    break;
                }
                if send.send(Ok(data)).is_err() {
                    break;
                }
                let Ok(next) = slots.recv() else { break };
                data = next;
            }
        });
        Self { ready, spare }
    }
}
mod cadence;
use cadence::Schedule;
pub struct Decoder {
    schedule: Schedule,
    history: std::collections::VecDeque<(Frame, crate::flow::History)>,
    retain: usize,
    stride: usize,
    // Stop the producer before disconnecting its reader on a seek.
    child: Process,
    prefetch: Option<Prefetch>,
    right: Option<(Process, Prefetch)>,
    pub next: usize,
    pub frame: Frame,
    pub motion: crate::flow::History,
}
impl Decoder {
    pub fn new(c: &Clip, start: usize, deep: bool) -> Result<Self> {
        Self::open(c, start, deep, deep, false, 1)
    }
    /// Keep recent frames only for interactive monitors. The
    /// streaming exporter and tracker never allocate this rewind window.
    pub fn monitor(c: &Clip, start: usize) -> Result<Self> {
        Self::monitor_stride(c, start, 1)
    }
    pub(crate) fn monitor_stride(c: &Clip, start: usize, stride: usize) -> Result<Self> {
        crate::gpu::prewarm();
        Self::open(c, start, true, false, false, stride).map(Self::with_rewind)
    }
    fn with_rewind(mut self) -> Self {
        let mb = std::env::var("ROSMO_REWIND_MB")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(160)
            .min(1024);
        self.retain = (mb * 1024 * 1024 / self.frame.bytes()).min(12);
        self
    }
    pub fn parallel_lenses(&self) -> bool {
        self.right.is_some()
    }
    pub fn can_display(&self, f: usize) -> bool {
        let Some(f) = self.schedule.position(f) else {
            return false;
        };
        f + self.stride * (usize::from(self.frame.id != 0) + self.history.len()) >= self.next
            && f <= self.next + self.stride * 12
            && f.abs_diff(self.next).is_multiple_of(self.stride)
    }
    pub fn display(
        &mut self,
        c: &Clip,
        f: usize,
        e: &Edit,
        lut: Option<&Lut>,
        dims: (usize, usize),
    ) -> Result<Vec<u8>> {
        let (frame, motion) = self.display_source(f)?;
        let flow = crate::gpu::prepare_flow(motion, frame, &c.rig, f, e.flow, None);
        Ok(frame.with_flow(&c.rig, f, e, lut, dims, flow))
    }
    pub(crate) fn display_source(
        &mut self,
        source: usize,
    ) -> Result<(&Frame, &mut crate::flow::History)> {
        let f = self
            .schedule
            .position(source)
            .context("Frame omitted by speed curve")?;
        ensure!(
            f.abs_diff(self.next).is_multiple_of(self.stride),
            "Frame outside playback cadence"
        );
        let (frame, motion) = if f + self.stride < self.next {
            let index = (self.next - f) / self.stride - 2;
            let (frame, motion) = self
                .history
                .get_mut(index)
                .context("Frame outside rewind window")?;
            (&*frame, motion)
        } else {
            self.advance_position(f)?;
            (&self.frame, &mut self.motion)
        };
        Ok((frame, motion))
    }
    pub fn playback(c: &Clip, start: usize) -> Result<Self> {
        Self::open(c, start, true, false, false, 1)
    }
    pub(crate) fn open(
        c: &Clip,
        start: usize,
        original: bool,
        deep: bool,
        still: bool,
        stride: usize,
    ) -> Result<Self> {
        Self::scheduled(c, start, original, deep, still, stride, Schedule::default())
    }
    pub(crate) fn sequence(
        c: &Clip,
        start: usize,
        deep: bool,
        part: &crate::sequence::Segment,
        rate: f64,
    ) -> Result<Self> {
        let stride = part.stride(rate);
        let schedule = if stride == 1 {
            Schedule::plan(part, start, rate)
        } else {
            Schedule::default()
        };
        let decoder = Self::scheduled(c, start, true, deep, false, stride, schedule)?;
        Ok(if deep { decoder } else { decoder.with_rewind() })
    }
    fn scheduled(
        c: &Clip,
        start: usize,
        original: bool,
        deep: bool,
        still: bool,
        stride: usize,
        schedule: Schedule,
    ) -> Result<Self> {
        let proxy = !original && c.proxy.is_some();
        let path = if proxy { c.preview_path() } else { &c.path };
        let side = if original { c.side } else { 1024 };
        let p010 = original && c.native_709 && std::env::var_os("ROSMO_RGB").is_none();
        let dual =
            p010 && !still && c.matched_tracks && std::env::var_os("ROSMO_SERIAL_LENSES").is_none();
        let bytes = side
            * side
            * if dual {
                3
            } else if p010 || !deep {
                6
            } else {
                12
            };
        let spawn = |lens: Option<usize>| -> Result<(Process, Option<Prefetch>)> {
            let mut cmd = ffmpeg();
            if cfg!(target_os = "macos") && !proxy && std::env::var_os("ROSMO_CPU").is_none() {
                cmd.args(["-hwaccel", "videotoolbox"]);
            }
            cmd.args([
                "-threads",
                "2",
                "-filter_complex_threads",
                "2",
                "-ss",
                &format!("{:.9}", c.seconds(start)),
                "-i",
            ])
            .arg(path);
            let mut filter = if let Some(i) = lens {
                format!("[0:v:{i}]")
            } else if proxy || c.rig.projection != 0. {
                "[0:v:0]".to_string()
            } else {
                "[0:v:0][0:v:1]hstack=inputs=2:shortest=1,".into()
            };
            let pix = if deep { "rgb48le" } else { "rgb24" };
            filter += &format!("fps={},", c.rate);
            if !schedule.filter().is_empty() {
                filter += schedule.filter();
                cmd.args(["-fps_mode", "passthrough"]);
            } else if stride > 1 {
                filter += &format!("select='not(mod(n,{stride}))',");
                cmd.args(["-fps_mode", "passthrough"]);
            }
            if p010 {
                filter += "format=p010le[out]";
            } else {
                filter += &format!(
                    "scale={}:{}:in_color_matrix=bt709:flags=bicubic,format={pix}[out]",
                    side * 2,
                    side
                );
            }
            // An idle high-resolution seek only needs one frame. Do not buffer
            // two more full fisheyes behind a stopped playhead.
            if still {
                cmd.args(["-frames:v", "1"]);
            }
            cmd.args([
                "-filter_complex",
                &filter,
                "-map",
                "[out]",
                "-threads:v",
                "1",
                "-f",
                "rawvideo",
                "pipe:1",
            ]);
            let streaming = original && !still;
            #[cfg(unix)]
            if streaming && let Some((rx, tx)) = frame_stream() {
                let child = Process(cmd.stdout(tx).spawn()?);
                return Ok((child, Some(Prefetch::start(rx, bytes, dual))));
            }
            let mut child = Process(cmd.stdout(Stdio::piped()).spawn()?);
            let reader =
                streaming.then(|| Prefetch::start(child.0.stdout.take().unwrap(), bytes, dual));
            Ok((child, reader))
        };
        let (child, prefetch) = spawn(dual.then_some(0))?;
        let right = if dual {
            let (other, input) = spawn(Some(1))?;
            Some((other, input.context("No right lens reader")?))
        } else {
            None
        };
        Ok(Self {
            history: Default::default(),
            retain: 0,
            schedule,
            stride,
            prefetch,
            child,
            right,
            next: start,
            motion: Default::default(),
            frame: Frame {
                side,
                id: 0,
                p010,
                data: vec![0; bytes],
                right: if dual { vec![0; bytes] } else { vec![] },
                deep,
            },
        })
    }
    pub fn advance(&mut self, f: usize) -> Result<()> {
        let pos = self
            .schedule
            .position(f)
            .context("Frame omitted by speed curve")?;
        self.advance_position(pos)
    }
    fn advance_position(&mut self, f: usize) -> Result<()> {
        ensure!(
            f + self.stride >= self.next && f.abs_diff(self.next).is_multiple_of(self.stride),
            "Decoder needs a seek"
        );
        while self.next <= f {
            let receive = |p: &Prefetch| -> Result<Vec<u8>> {
                p.ready
                    .recv()
                    .context("Frame reader disconnected")?
                    .with_context(|| format!("Cannot decode frame {}", self.next))
            };
            if let Some(p) = &self.prefetch {
                let data = receive(p)?;
                let right = if let Some((_, r)) = &self.right {
                    receive(r).context("Right lens")?
                } else {
                    vec![]
                };
                // Swap the pair only after both reads succeeded. Recycle
                // allocations together so rewind never mixes two instants.
                let mut old = std::mem::replace(&mut self.frame.data, data);
                let mut other = std::mem::replace(&mut self.frame.right, right);
                if self.retain > 0 && self.frame.id != 0 {
                    let recycle = if self.history.len() == self.retain {
                        let frame = self.history.pop_back().unwrap().0;
                        (frame.data, frame.right)
                    } else {
                        (vec![0; old.len()], vec![0; other.len()])
                    };
                    self.history.push_front((
                        Frame {
                            data: old,
                            right: other,
                            ..self.frame
                        },
                        self.motion.clone(),
                    ));
                    (old, other) = recycle;
                }
                let _ = p.spare.send(old);
                if let Some((_, r)) = &self.right {
                    let _ = r.spare.send(other);
                }
            } else {
                self.child
                    .0
                    .stdout
                    .as_mut()
                    .unwrap()
                    .read_exact(&mut self.frame.data)
                    .with_context(|| format!("Cannot decode frame {}", self.next))?;
            }
            self.frame.fresh();
            self.next += self.stride;
        }
        Ok(())
    }
}

pub fn cover(path: &Path) -> Result<Vec<u8>> {
    let out = ffmpeg()
        .arg("-i")
        .arg(path)
        .args([
            "-map",
            if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("osv"))
            {
                "0:v:2"
            } else {
                "0:v:0"
            },
            "-frames:v",
            "1",
            "-vf",
            "scale=160:80",
            "-pix_fmt",
            "rgba",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .output()?;
    ensure!(out.stdout.len() == 160 * 80 * 4, "No embedded cover");
    Ok(out.stdout)
}
// Sparse decodes can seek independently. Bound both outstanding FFmpeg
// processes and decoded memory. Render on the caller to share GPU resources.
fn samples(c: &Clip, frames: &[usize], mut visit: impl FnMut(usize, &Frame) -> bool) -> Result<()> {
    let dense = frames.windows(2).all(|f| f[1] - f[0] <= 11);
    if dense || c.proxy.is_none() {
        let mut d = Decoder::new(c, frames[0], false)?;
        for (i, &f) in frames.iter().enumerate() {
            if f > d.next + 10 {
                d = Decoder::new(c, f, false)?;
            }
            d.advance(f)?;
            if !visit(i, &d.frame) {
                break;
            }
        }
        return Ok(());
    }
    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::sync_channel(1);
        let workers = frames.len().min(3);
        for lane in 0..workers {
            let tx = tx.clone();
            scope.spawn(move || {
                for i in (lane..frames.len()).step_by(workers) {
                    let f = frames[i];
                    let frame = Decoder::open(c, f, false, false, true, 1).and_then(|mut d| {
                        d.advance(f)?;
                        Ok(d.frame)
                    });
                    if tx.send((i, frame)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        for (i, frame) in rx {
            if !visit(i, &frame?) {
                break;
            }
        }
        Ok(())
    })
}
pub fn filmstrip(c: &Clip, send: impl FnMut(usize, Vec<u8>) -> bool) {
    filmstrip_window(c, &Edit::new(c.frames), 0..c.frames, send)
}
pub fn filmstrip_window(
    c: &Clip,
    e: &Edit,
    range: std::ops::Range<usize>,
    mut send: impl FnMut(usize, Vec<u8>) -> bool,
) {
    if range.is_empty() || range.end > c.frames {
        return;
    }
    let frames: Vec<_> = (0..12)
        .map(|i| range.start + range.len() * (2 * i + 1) / 24)
        .collect();
    let _ = samples(c, &frames, |i, frame| {
        send(i, frame.render(&c.rig, frames[i], e, None, (160, 90)))
    });
}
#[derive(serde::Serialize)]
pub struct Sheet {
    columns: usize,
    tile: [usize; 2],
    frames: Vec<usize>,
    proxy: bool,
}
/// Small, row-major visual index for automation. Sample bin centers so
/// brief trims and nonzero in points remain inside the edit.
pub fn sheet(c: &Clip, e: &Edit, lut: Option<&Lut>, count: usize, path: &Path) -> Result<Sheet> {
    e.validate(c.frames)?;
    ensure!(
        (1..=36).contains(&count) && !path.exists(),
        "Choose 1–36 tiles and a new PNG path"
    );
    let count = count.min(e.end - e.start);
    let (w, h) = match e.format {
        0 => (480, 270),
        1 => (216, 384),
        2 => (320, 320),
        _ => (512, 256),
    };
    let cols = count.min(if e.format == 1 { 6 } else { 4 });
    let width = cols * w;
    let height = count.div_ceil(cols) * h;
    let mut data = vec![0u8; width * height * 4];
    let frames: Vec<_> = (0..count)
        .map(|k| e.start + (e.end - e.start) * (2 * k + 1) / (2 * count))
        .collect();
    samples(c, &frames, |k, frame| {
        let bytes = frame.render(&c.rig, frames[k], e, lut, (w, h));
        for (y, row) in bytes.chunks_exact(w * 4).enumerate() {
            let start = ((k / cols * h + y) * width + k % cols * w) * 4;
            data[start..start + w * 4].copy_from_slice(row);
        }
        true
    })?;
    write_png(path, width, height, &data, false)?;
    Ok(Sheet {
        columns: cols,
        tile: [w, h],
        frames,
        proxy: c.proxy.is_some(),
    })
}
pub(crate) fn write_png(path: &Path, w: usize, h: usize, data: &[u8], deep: bool) -> Result<()> {
    let tmp = tempfile::NamedTempFile::new_in(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    let mut encoder = png::Encoder::new(tmp.as_file(), w as u32, h as u32);
    if deep {
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Sixteen);
    } else {
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
    }
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(data)?;
    writer.finish()?;
    tmp.persist_noclobber(path)?;
    Ok(())
}
pub fn snapshot(c: &Clip, e: &Edit, lut: Option<&Lut>, frame: usize, path: &Path) -> Result<()> {
    let mut d = Decoder::open(c, frame, true, true, true, 1)?;
    d.advance(frame)?;
    let (w, h) = e.dimensions(false);
    let mut data = d.frame.render(&c.rig, frame, e, lut, (w, h));
    for ch in data.as_chunks_mut::<2>().0 {
        ch.swap(0, 1)
    }
    write_png(path, w, h, &data, true)
}

pub fn export(
    c: &Clip,
    edit: &Edit,
    lut: Option<&Lut>,
    path: &Path,
    progress: impl FnMut(usize) -> bool,
) -> Result<()> {
    encode(c, edit, lut, path, false, progress)
}
pub(crate) fn encoder(
    edit: &Edit,
    preview: bool,
    packed: bool,
    rate: &str,
    fps: f64,
    audio: impl FnOnce(&mut Command) -> Result<bool>,
) -> Result<Command> {
    let (w, h) = edit.dimensions(preview);
    let mut enc = ffmpeg();
    if packed {
        enc.args([
            "-color_range",
            "tv",
            "-colorspace",
            "bt709",
            "-chroma_sample_location",
            "left",
        ]);
    }
    enc.args([
        "-y",
        "-filter_threads",
        "2",
        "-f",
        "rawvideo",
        "-pixel_format",
        if packed {
            if edit.hevc { "p010le" } else { "nv12" }
        } else if preview {
            "rgba"
        } else {
            "rgb48le"
        },
        "-video_size",
        &format!("{w}x{h}"),
        "-framerate",
        rate,
        "-i",
        "pipe:0",
    ]);
    if audio(&mut enc)? {
        enc.args(["-c:a", "aac", "-b:a", "256k"]);
    }
    enc.args([
        "-threads:v",
        "4",
        "-map_metadata",
        "-1",
        "-vf",
        if packed {"setparams=range=limited:color_primaries=bt709:color_trc=bt709:colorspace=bt709"}else{"scale=out_color_matrix=bt709:out_range=tv,setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709"},
        "-colorspace",
        "bt709",
        "-color_trc",
        "bt709",
        "-color_primaries",
        "bt709",
    ]);
    let quality = edit.quality as usize;
    let speed = ["veryfast", "fast", "medium"][quality];
    let crf = ["23", "17", "14"][quality];
    if edit.hardware {
        let name = match (cfg!(target_os = "macos"), edit.hevc) {
            (true, true) => "hevc_videotoolbox",
            (true, false) => "h264_videotoolbox",
            (false, true) => "hevc_nvenc",
            (false, false) => "h264_nvenc",
        };
        let bitrate =
            (w as f64 * h as f64 * fps * [0.16, 0.33, 0.55][quality]).clamp(6e6, 240e6) as u64;
        enc.args([
            "-c:v",
            name,
            "-pix_fmt",
            if edit.hevc { "p010le" } else { "nv12" },
            "-b:v",
            &bitrate.to_string(),
        ]);
        if edit.hevc {
            enc.args(["-tag:v", "hvc1", "-profile:v", "main10"]);
        }
    } else if edit.hevc {
        enc.args([
            "-c:v",
            "libx265",
            "-pix_fmt",
            "yuv420p10le",
            "-tag:v",
            "hvc1",
            "-preset",
            speed,
            "-crf",
            crf,
            "-x265-params",
            "log-level=error",
        ]);
    } else {
        enc.args([
            "-c:v", "libx264", "-pix_fmt", "yuv420p", "-preset", speed, "-crf", crf,
        ]);
    }
    enc.args(["-color_range", "tv"]);
    if packed {
        enc.args(["-chroma_sample_location", "left"]);
    }
    if edit.format != 3 {
        enc.args(["-movflags", "+faststart"]);
    }
    Ok(enc)
}
pub(crate) enum Delivery {
    Gpu(Box<Packet>),
    Bytes(Vec<u8>, Option<Box<VideoSlot>>),
}
/// Two slots overlap GPU work and encoder I/O. Keep the readback mapped
/// for repeated frames instead of re-rendering or copying the image.
pub(crate) fn pump(
    mut pipe: impl Write + Send,
    packed: bool,
    total: usize,
    mut captions: Option<crate::captions::Writer<'_>>,
    mut render: impl FnMut(usize, Option<VideoSlot>) -> Result<(Delivery, usize)>,
) -> Result<()> {
    std::thread::scope(|scope| -> Result<()> {
        let (frames, queue) = mpsc::sync_channel::<(Delivery, usize)>(1);
        let (recycle, available) = mpsc::channel();
        if packed {
            for _ in 0..2 {
                recycle.send(VideoSlot::empty()).unwrap();
            }
        }
        let writer = scope.spawn(move || -> Result<()> {
            let mut f = 0;
            for (frame, count) in queue {
                let mut write = |bytes: &[u8]| -> Result<()> {
                    for _ in 0..count {
                        if let Some(writer) = &mut captions {
                            writer.write(&mut pipe, f, bytes)?;
                        } else {
                            pipe.write_all(bytes)
                                .context("Encoder stopped. Check disk space and FFmpeg codecs")?;
                        }
                        f += 1;
                    }
                    Ok(())
                };
                let slot = match frame {
                    Delivery::Gpu(job) => Some(job.consume(write)?),
                    Delivery::Bytes(bytes, slot) => {
                        write(&bytes)?;
                        slot.map(|s| *s)
                    }
                };
                if let Some(slot) = slot {
                    let _ = recycle.send(slot);
                }
            }
            Ok(())
        });
        let mut done = 0;
        while done < total {
            let slot = if packed {
                let Ok(s) = available.recv() else { break };
                Some(s)
            } else {
                None
            };
            let (frame, n) = render(done, slot)?;
            ensure!(n > 0 && n <= total - done, "Invalid frame count");
            if frames.send((frame, n)).is_err() {
                break;
            }
            done += n;
        }
        drop(frames);
        writer
            .join()
            .map_err(|_| anyhow::anyhow!("Encoder thread failed"))??;
        ensure!(done == total, "Incomplete video");
        Ok(())
    })
}
pub fn encode(
    c: &Clip,
    edit: &Edit,
    lut: Option<&Lut>,
    path: &Path,
    preview: bool,
    mut progress: impl FnMut(usize) -> bool,
) -> Result<()> {
    edit.validate(c.frames)?;
    ensure!(!path.exists(), "Choose a new name. File already exists.");
    ensure!(edit.lut.is_none() || lut.is_some(), "Selected LUT missing");
    let temp = tempfile::Builder::new()
        .suffix(".mp4")
        .tempfile_in(path.parent().unwrap_or(Path::new(".")))?;
    let (w, h) = edit.dimensions(preview);
    crate::gpu::prewarm();
    let mut dec = if preview {
        Decoder::playback(c, edit.start)?
    } else {
        Decoder::new(c, edit.start, true)?
    };
    let packed = crate::gpu::can_encode(dec.frame.bytes(), (w, h), edit.hevc, lut);
    let enc = encoder(edit, preview, packed, &c.rate, c.fps, |enc| {
        crate::audio::mix(enc, c, edit, edit.start, false)
    })?;
    let (mut proc, input) = start_encoder(enc, temp.path())?;
    pump(
        input,
        packed,
        edit.end - edit.start,
        None,
        |offset, slot| {
            ensure!(progress(offset), "Export canceled");
            let f = edit.start + offset;
            dec.advance(f)?;
            let output = if let Some(mut slot) = slot {
                let flow = crate::gpu::prepare_flow(
                    &mut dec.motion,
                    &dec.frame,
                    &c.rig,
                    f,
                    edit.flow,
                    Some(&mut slot),
                );
                Delivery::Gpu(Box::new(slot.submit(&crate::video::Render {
                    frame: &dec.frame,
                    rig: &c.rig,
                    f,
                    e: edit,
                    lut,
                    dims: (w, h),
                    flow,
                })?))
            } else {
                let flow = dec.motion.at(&dec.frame, &c.rig, f, edit.flow);
                Delivery::Bytes(
                    dec.frame.with_flow(&c.rig, f, edit, lut, (w, h), flow),
                    None,
                )
            };
            Ok((output, 1))
        },
    )?;
    ensure!(proc.0.wait()?.success(), "FFmpeg encode failed");
    if !progress(edit.end - edit.start) {
        bail!("Export canceled")
    }
    if edit.format == 3 {
        tag_panorama(temp.as_file())?;
    }
    temp.persist_noclobber(path)?;
    Ok(())
}

// Add the Spherical Video V2 boxes to FFmpeg's first video sample entry.
// moov must be last so the media offsets in stco/co64 remain valid.
pub(crate) fn tag_panorama(mut file: &File) -> Result<()> {
    let length = file.metadata()?.len();
    let mut pos = 0u64;
    loop {
        let mut head = [0; 8];
        file.seek(SeekFrom::Start(pos))?;
        file.read_exact(&mut head)?;
        let mut n = u32::from_be_bytes(head[..4].try_into()?) as u64;
        if n == 1 {
            let mut ext = [0; 8];
            file.read_exact(&mut ext)?;
            n = u64::from_be_bytes(ext)
        }
        ensure!(n >= 8 && n <= length - pos, "Invalid MP4 box");
        if &head[4..] == b"moov" {
            ensure!(
                pos + n == length && n < 256_000_000,
                "Expected trailing moov"
            );
            break;
        }
        pos += n;
    }
    let mut buf = Vec::new();
    file.seek(SeekFrom::Start(pos))?;
    file.read_to_end(&mut buf)?;
    let mut cursor = 0;
    let mut parents = vec![];
    let mut end = buf.len();
    for kind in [
        b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd", b"avc1",
    ] {
        loop {
            ensure!(cursor + 8 <= end, "Missing video sample entry");
            let size = u32::from_be_bytes(buf[cursor..cursor + 4].try_into()?) as usize;
            ensure!(size >= 8 && cursor + size <= end, "Invalid MP4 size");
            let tag = &buf[cursor + 4..cursor + 8];
            if tag == kind || (kind == b"avc1" && tag == b"hvc1") {
                parents.push((cursor, size));
                end = cursor + size;
                cursor += if kind == b"stsd" { 16 } else { 8 };
                break;
            }
            cursor += size;
        }
    }
    fn atom(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
        [&((body.len() + 8) as u32).to_be_bytes()[..], tag, body].concat()
    }
    let projection = atom(
        b"proj",
        &[atom(b"prhd", &[0; 16]), atom(b"equi", &[0; 20])].concat(),
    );
    let sv3d = atom(
        b"sv3d",
        &[atom(b"svhd", b"\0\0\0\0rosmo\0"), projection].concat(),
    );
    let extra = [atom(b"st3d", &[0; 5]), sv3d].concat();
    for (start, n) in parents {
        buf[start..start + 4].copy_from_slice(&((n + extra.len()) as u32).to_be_bytes());
    }
    buf.splice(end..end, extra);
    file.seek(SeekFrom::Start(pos))?;
    file.write_all(&buf)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn buffered_prefetch_keeps_frame_boundaries_and_rejects_short_reads() -> Result<()> {
        let Some((rx, mut tx)) = frame_stream() else {
            return Ok(());
        };
        // Cross the socket capacity and fragment both frames on purpose.
        let size = 512 * 1024 + 7;
        let reader = Prefetch::start(rx, size, true);
        let writer = std::thread::spawn(move || -> std::io::Result<()> {
            for value in [15u8, 93] {
                for part in vec![value; size].chunks(4093) {
                    tx.write_all(part)?;
                }
            }
            tx.write_all(&[1; 17])
        });
        for value in [15u8, 93] {
            let data = reader.ready.recv()??;
            assert_eq!(data, vec![value; size]);
            if value == 15 {
                reader.spare.send(data).unwrap();
            }
        }
        writer.join().unwrap()?;
        assert_eq!(
            reader.ready.recv()?.unwrap_err().kind(),
            std::io::ErrorKind::UnexpectedEof
        );
        Ok(())
    }

    /// Compare final YUV planes before lossy compression. Set
    /// ROSMO_TEST_PROJECT to audit a whole real edit on a GPU.
    #[test]
    #[ignore = "Optional full GPU check with ROSMO_TEST_PROJECT"]
    fn parallel_delivery_matches_framesync() -> Result<()> {
        let Some(path) = std::env::var_os("ROSMO_TEST_PROJECT") else {
            return Ok(());
        };
        let doc = crate::project::Project::open(Path::new(&path))?;
        let e = &doc.edit;
        let lut = doc.lut()?;
        let mut c = doc.clip()?;
        let c = Arc::get_mut(&mut c).unwrap();
        let mut split = Decoder::new(c, e.start, true)?;
        assert!(split.parallel_lenses());
        c.matched_tracks = false;
        let mut joined = Decoder::new(c, e.start, true)?;
        let (mut a, mut b) = (VideoSlot::empty(), VideoSlot::empty());
        let mut reference = vec![];
        for f in e.start..e.end {
            let render = |d: &mut Decoder, mut slot: VideoSlot| -> Result<Packet> {
                d.advance(f)?;
                // Exercise the pipelined upload against a synchronous reference.
                let flow = if d.parallel_lenses() {
                    crate::gpu::prepare_flow(
                        &mut d.motion,
                        &d.frame,
                        &c.rig,
                        f,
                        e.flow,
                        Some(&mut slot),
                    )
                } else {
                    d.motion.at(&d.frame, &c.rig, f, e.flow)
                };
                slot.submit(&crate::video::Render {
                    frame: &d.frame,
                    rig: &c.rig,
                    f,
                    e,
                    lut: lut.as_deref(),
                    dims: e.dimensions(false),
                    flow,
                })
            };
            let left = render(&mut split, a)?;
            let right = render(&mut joined, b)?;
            a = left.consume(|bytes| {
                reference.clear();
                reference.extend_from_slice(bytes);
                Ok(())
            })?;
            b = right.consume(|bytes| {
                ensure!(
                    bytes == reference,
                    "Mismatched GPU delivery at source frame {f}"
                );
                Ok(())
            })?;
        }
        eprintln!("Matched {} pre-encode frames", e.end - e.start);
        Ok(())
    }

    #[test]
    #[ignore = "Requires ROSMO_TEST_CLIP with matched P010 tracks"]
    fn parallel_lenses_match_framesync() -> Result<()> {
        let path = PathBuf::from(std::env::var_os("ROSMO_TEST_CLIP").unwrap());
        let mut c = Clip::load(&path)?;
        let clip = Arc::get_mut(&mut c).unwrap();
        assert!(clip.matched_tracks && clip.native_709);
        let start = clip.frames / 2;
        if std::env::var_os("ROSMO_RGB").is_some()
            || std::env::var_os("ROSMO_SERIAL_LENSES").is_some()
        {
            return Ok(());
        }
        let mut split = Decoder::monitor_stride(clip, start, 2)?;
        assert!(split.right.is_some());
        clip.matched_tracks = false;
        let mut packed = Decoder::monitor_stride(clip, start, 2)?;
        let e = Edit::new(clip.frames);
        let dims = (324, 182);
        let mut first = None;
        for f in [start, start + 2, start + 4] {
            split.advance(f)?;
            packed.advance(f)?;
            let row_bytes = clip.side * 2;
            for ((l, r), both) in split
                .frame
                .data
                .chunks_exact(row_bytes)
                .zip(split.frame.right.chunks_exact(row_bytes))
                .zip(packed.frame.data.chunks_exact(2 * row_bytes))
            {
                assert!(l == &both[..row_bytes] && r == &both[row_bytes..]);
            }
            let pixels = split.display(clip, f, &e, None, dims)?;
            assert!(pixels == packed.display(clip, f, &e, None, dims)?);
            assert!(pixels == packed.display(clip, f, &e, None, dims)?);
            first.get_or_insert(pixels);
        }
        if split.can_display(start) {
            assert!(first.unwrap() == split.display(clip, start, &e, None, dims)?);
        }
        Ok(())
    }

    #[test]
    #[ignore = "Requires ROSMO_TEST_CLIP"]
    fn native_djmd_matches_ffmpeg() -> Result<()> {
        let path = PathBuf::from(std::env::var_os("ROSMO_TEST_CLIP").unwrap());
        for source in [path.clone(), path.with_extension("LRF")] {
            if !source.exists() {
                continue;
            }
            let started = std::time::Instant::now();
            let bytes = metadata_track(&source)?;
            let mut a = Rig::parse(&bytes)?;
            let native = started.elapsed();
            let started = std::time::Instant::now();
            let mut b = read_rig_ffmpeg(&source)?;
            let ff = started.elapsed();
            eprintln!(
                "{} native metadata + calibration {native:?} vs FFmpeg {ff:?}",
                source.display()
            );
            a.stabilize(30.);
            b.stabilize(30.);
            let n = Clip::load(&path)?.frames;
            for i in 0..n {
                assert_eq!(a.pose(i, 1), b.pose(i, 1));
            }
        }
        let c = Clip::load(&path)?;
        let mut full = Decoder::new(&c, 2, true)?;
        let mut fast = Decoder::open(&c, 2, true, true, false, 4)?;
        let mut monitor = Decoder::monitor_stride(&c, 2, 4)?;
        for f in [2, 6, 10] {
            full.advance(f)?;
            fast.advance(f)?;
            assert!(full.frame.data == fast.frame.data && full.frame.right == fast.frame.right);
            monitor.advance(f)?;
            assert!(!monitor.can_display(f + 1));
            if f > 2 && monitor.retain > 0 {
                assert!(monitor.can_display(f - 4));
            }
        }
        Ok(())
    }
    #[test]
    #[ignore = "Set ROSMO_TEST_CLIP to a short dual-lens OSV"]
    fn round_trip_osv() -> Result<()> {
        let c = Clip::load(Path::new(
            &std::env::var_os("ROSMO_TEST_CLIP").expect("Set ROSMO_TEST_CLIP"),
        ))?;
        let dir = tempfile::tempdir()?;
        let mut e = Edit::new(c.frames);
        e.size = 0;
        e.start = c.frames - 4;
        e.set_camera(e.start, [174., 0., 0., 90.], true);
        e.set_camera(e.end - 1, [-174., 0., 0., 90.], true);
        e.grade[2] = 12.;
        let path = dir.path().join("test.mp4");
        assert!(export(&c, &e, None, &path, |_| false).is_err());
        assert!(!path.exists());
        export(&c, &e, None, &path, |_| true)?;
        assert!(export(&c, &e, None, &path, |_| true).is_err());
        let out = probe(&path)?;
        assert_eq!(out[0]["width"], 1280);
        assert!((duration(&out[0]) - 4. / c.fps).abs() < 0.001);
        e.format = 3;
        e.hevc = true;
        e.start = 0;
        e.end = 2;
        let eq = dir.path().join("eq.mp4");
        export(&c, &e, None, &eq, |_| true)?;
        let out = tool("ffprobe")
            .args(["-v", "error", "-of", "json", "-show_streams"])
            .arg(&eq)
            .output()?;
        let tags = String::from_utf8(out.stdout)?;
        for tag in ["equirectangular", "yuv420p10le", "aac"] {
            assert!(tags.contains(tag), "{tags}")
        }
        for (file, projection) in [(&path, 16. / 9.), (&eq, -1.)] {
            let video = Clip::load(file)?;
            assert_eq!(video.rig.projection, projection);
            let mut d = Decoder::new(&video, 0, false)?;
            d.advance(0)?;
            let mut view = Edit::new(video.frames);
            if projection < 0. {
                view.curvature = 0.92;
                view.action_lens = true;
            }
            view.blur = 2;
            view.keys = vec![(0, [0., 0., 0., 90.]), (1, [5., 0., 0., 95.])];
            let flow = crate::flow::Flow::new(&d.frame, &video.rig, true);
            assert!(flow.0.is_empty());
            let r = crate::video::Render {
                frame: &d.frame,
                rig: &video.rig,
                f: 0,
                e: &view,
                lut: None,
                dims: (320, 180),
                flow: &flow,
            };
            let cpu = r.cpu();
            let gpu = d.frame.render(&video.rig, 0, &view, None, r.dims);
            let mean = cpu
                .iter()
                .zip(&gpu)
                .map(|(a, b)| a.abs_diff(*b) as usize)
                .sum::<usize>() as f32
                / cpu.len() as f32;
            assert!(mean < 1.5, "projection discrepancy {mean}");
        }
        let png = dir.path().join("still.png");
        snapshot(&c, &e, None, 0, &png)?;
        assert_eq!(&fs::read(png)?[..8], b"\x89PNG\r\n\x1a\n");
        Ok(())
    }
    use std::fs;
}
