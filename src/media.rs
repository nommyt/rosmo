use crate::{
    djmd::Rig,
    edit::{Edit, Frame, Lut},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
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
            "stream=width,height,duration,r_frame_rate",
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
    pub rig: Rig,
}
impl Clip {
    pub fn load(path: &Path) -> Result<Arc<Self>> {
        let streams = probe(path)?;
        ensure!(streams.len() == 2, "Expected two video tracks in the OSV");
        let first = &streams[0];
        let side = first["width"].as_u64().unwrap_or(0) as usize;
        ensure!(
            (500..=8192).contains(&side)
                && streams
                    .iter()
                    .all(|v| v["width"] == side && v["height"] == side),
            "Unsupported fisheye dimensions"
        );
        let rate = first["r_frame_rate"]
            .as_str()
            .context("Missing frame rate")?
            .to_string();
        let (n, d) = rate.split_once('/').context("Invalid rate")?;
        let fps = n.parse::<f64>()? / d.parse::<f64>()?;
        let secs = duration(first).min(duration(&streams[1]));
        ensure!(
            (1.0..=240.).contains(&fps) && secs.is_finite() && secs * fps >= 1.,
            "Invalid timing"
        );
        let frames = (fps * secs).round() as usize;
        let proxy = ["LRF", "lrf"]
            .map(|ext| path.with_extension(ext))
            .into_iter()
            .find(|p| {
                probe(p).is_ok_and(|s| {
                    s.len() == 1
                        && s[0]["width"] == 2048
                        && s[0]["height"] == 1024
                        && (duration(&s[0]) - secs).abs() < 0.5 / fps
                })
            });
        let mut rig = read_rig(proxy.as_deref().unwrap_or(path)).or_else(|err| {
            if proxy.is_some() {
                read_rig(path)
            } else {
                Err(err)
            }
        })?;
        rig.stabilize(fps as f32);
        Ok(Arc::new(Self {
            path: path.into(),
            proxy,
            frames,
            fps,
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
fn read_rig(path: &Path) -> Result<Rig> {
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
pub struct Decoder {
    child: Process,
    pub next: usize,
    pub frame: Frame,
    pub motion: crate::flow::History,
}
impl Decoder {
    pub fn new(c: &Clip, start: usize, deep: bool) -> Result<Self> {
        Self::open(c, start, deep, deep)
    }
    pub fn detail(c: &Clip, start: usize) -> Result<Self> {
        Self::open(c, start, true, false)
    }
    fn open(c: &Clip, start: usize, original: bool, deep: bool) -> Result<Self> {
        let proxy = !original && c.proxy.is_some();
        let path = if proxy { c.preview_path() } else { &c.path };
        let side = if original { c.side } else { 1024 };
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
        let mut filter = if proxy {
            "[0:v:0]".to_string()
        } else {
            "[0:v:0][0:v:1]hstack=inputs=2:shortest=1,".into()
        };
        let pix = if deep { "rgb48le" } else { "rgb24" };
        filter += &format!(
            "fps={},scale={}:{}:in_color_matrix=bt709:flags=bicubic,format={pix}[out]",
            c.rate,
            side * 2,
            side
        );
        // An idle high-resolution seek only needs one frame. Do not buffer
        // two more full fisheyes behind a stopped playhead.
        if original && !deep {
            cmd.args(["-frames:v", "1"]);
        }
        let child = cmd
            .args([
                "-filter_complex",
                &filter,
                "-map",
                "[out]",
                "-threads:v",
                "1",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .stdout(Stdio::piped())
            .spawn()?;
        Ok(Self {
            child: Process(child),
            next: start,
            motion: Default::default(),
            frame: Frame {
                side,
                data: vec![0; side * side * if deep { 12 } else { 6 }],
                deep,
            },
        })
    }
    pub fn advance(&mut self, f: usize) -> Result<()> {
        ensure!(f + 1 >= self.next, "Decoder needs a seek");
        while self.next <= f {
            self.child
                .0
                .stdout
                .as_mut()
                .unwrap()
                .read_exact(&mut self.frame.data)
                .with_context(|| format!("Cannot decode frame {}", self.next))?;
            self.next += 1;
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
            "0:v:2",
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
pub fn filmstrip(c: &Clip, mut send: impl FnMut(usize, Vec<u8>) -> bool) {
    for i in 0..12 {
        let f = c.frames * (2 * i + 1) / 24;
        let Ok(mut d) = Decoder::new(c, f, false) else {
            break;
        };
        if d.advance(f).is_err() {
            continue;
        }
        let tile = d
            .frame
            .render(&c.rig, f, &Edit::new(c.frames), None, (160, 90));
        if !send(i, tile) {
            break;
        }
    }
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
    let mut dec = Decoder::new(c, edit.start, !preview)?;
    let mut enc = ffmpeg();
    enc.args([
        "-y",
        "-filter_threads",
        "2",
        "-f",
        "rawvideo",
        "-pixel_format",
        if preview { "rgba" } else { "rgb48le" },
        "-video_size",
        &format!("{w}x{h}"),
        "-framerate",
        &c.rate,
        "-i",
        "pipe:0",
    ]);
    if crate::audio::mix(&mut enc, c, edit, edit.start, false)? {
        enc.args(["-c:a", "aac", "-b:a", "256k"]);
    }
    enc.args([
        "-threads:v",
        "4",
        "-map_metadata",
        "-1",
        "-vf",
        "scale=out_color_matrix=bt709:out_range=tv,setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709",
        "-colorspace",
        "bt709",
        "-color_trc",
        "bt709",
        "-color_primaries",
        "bt709",
    ]);
    if edit.hardware {
        let name = match (cfg!(target_os = "macos"), edit.hevc) {
            (true, true) => "hevc_videotoolbox",
            (true, false) => "h264_videotoolbox",
            (false, true) => "hevc_nvenc",
            (false, false) => "h264_nvenc",
        };
        let bitrate = (w as f64 * h as f64 * c.fps * 0.33).clamp(6e6, 240e6) as u64;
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
            "fast",
            "-crf",
            "17",
            "-x265-params",
            "log-level=error",
        ]);
    } else {
        enc.args([
            "-c:v", "libx264", "-pix_fmt", "yuv420p", "-preset", "fast", "-crf", "17",
        ]);
    }
    if edit.format != 3 {
        enc.args(["-movflags", "+faststart"]);
    }
    let mut proc = Process(enc.arg(temp.path()).stdin(Stdio::piped()).spawn()?);
    let mut pipe = proc.0.stdin.take().unwrap();
    for f in edit.start..edit.end {
        if !progress(f - edit.start) {
            bail!("Export canceled")
        }
        dec.advance(f)?;
        let flow = dec.motion.at(&dec.frame, &c.rig, f, edit.flow);
        let frame = dec.frame.with_flow(&c.rig, f, edit, lut, (w, h), flow);
        pipe.write_all(&frame)
            .context("Encoder stopped. Check disk space and FFmpeg codecs")?;
    }
    drop(pipe);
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
fn tag_panorama(mut file: &File) -> Result<()> {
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
            .arg(eq)
            .output()?;
        let tags = String::from_utf8(out.stdout)?;
        for tag in ["equirectangular", "yuv420p10le", "aac"] {
            assert!(tags.contains(tag), "{tags}")
        }
        let png = dir.path().join("still.png");
        crate::snapshot(&c, &e, None, 0, &png)?;
        assert_eq!(&fs::read(png)?[..8], b"\x89PNG\r\n\x1a\n");
        Ok(())
    }
    use std::fs;
}
