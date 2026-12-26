//! Compute backend shared by Metal and Vulkan. Each worker keeps its own
//! reusable upload/readback buffers. The UI never waits on a GPU fence.
use crate::{
    color::Grade,
    djmd::Rig,
    flow::{Flow, History},
    video::{Frame, Render},
};
use anyhow::{Context, Result, bail, ensure};
use glam::Mat3;
use pollster::block_on;
use std::{cell::RefCell, sync::OnceLock};
use wgpu::*;
static DEVICE: OnceLock<Result<Engine, String>> = OnceLock::new();
thread_local! {static SCRATCH:RefCell<Option<Buffers>>=const{RefCell::new(None)};}
struct Engine {
    device: Device,
    queue: Queue,
    pipeline: ComputePipeline,
    video: ComputePipeline,
    shared: bool,
    name: String,
    limit: u64,
}
struct Buffers {
    src: Buffer,
    // After submission the next write mapping is queued alongside readback.
    // The buffer remains owned by this slot until its last render completes.
    remap: Option<std::sync::mpsc::Receiver<Result<(), BufferAsyncError>>>,
    out: Buffer,
    params: Buffer,
    lut: Buffer,
    flow: Buffer,
    read: Buffer,
    bind: BindGroup,
    sizes: [usize; 3],
    frame_id: u64,
    lut_id: u64,
}
fn device() -> Option<&'static Engine> {
    DEVICE
        .get_or_init(|| match Engine::init() {
            Ok(g) => {
                eprintln!("rosmo: {}", g.name);
                Ok(g)
            }
            Err(e) => {
                eprintln!("rosmo: using CPU ({e:#})");
                Err(e.to_string())
            }
        })
        .as_ref()
        .ok()
}
/// Overlap device discovery and pipeline creation with decoder startup.
/// The normal render path initializes synchronously if spawning fails.
pub fn prewarm() {
    static START: std::sync::Once = std::sync::Once::new();
    if DEVICE.get().is_none() && std::env::var_os("ROSMO_CPU").is_none() {
        START.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("rosmo-gpu".into())
                .spawn(|| {
                    device();
                });
        });
    }
}

pub fn label() -> String {
    match DEVICE.get() {
        Some(Ok(g)) => g.name.clone(),
        Some(Err(_)) => "CPU".into(),
        None => "Initializing".into(),
    }
}
// Ownership moves to the writer until the GPU has finished and FFmpeg
// has consumed the frame. No CPU-sized RGB copy is made for video.
struct Pending {
    read: Buffer,
    size: u64,
    index: Option<SubmissionIndex>,
    ready: std::sync::mpsc::Receiver<Result<(), BufferAsyncError>>,
}
impl Pending {
    fn consume<T>(self, use_bytes: impl FnOnce(&[u8]) -> Result<T>) -> Result<T> {
        device().context("No GPU")?.device.poll(PollType::Wait {
            submission_index: self.index,
            timeout: None,
        })?;
        self.ready.recv()??;
        let value = use_bytes(&self.read.slice(..self.size).get_mapped_range()?);
        self.read.unmap();
        value
    }
}
pub(crate) struct VideoSlot(Option<Buffers>);
pub(crate) struct Packet(VideoSlot, Pending);
impl Packet {
    pub fn consume(self, use_bytes: impl FnOnce(&[u8]) -> Result<()>) -> Result<VideoSlot> {
        self.1.consume(use_bytes)?;
        Ok(self.0)
    }
}
impl VideoSlot {
    pub fn empty() -> Self {
        Self(None)
    }
    pub fn submit(mut self, r: &Render) -> Result<Packet> {
        let job = device().context("No GPU")?.submit(r, &mut self.0, true)?;
        Ok(Packet(self, job))
    }
}
pub(crate) fn can_encode(
    source_bytes: usize,
    dims: (usize, usize),
    hevc: bool,
    lut: Option<&crate::color::Lut>,
) -> bool {
    let (w, h) = dims;
    if !w.is_multiple_of(4)
        || !h.is_multiple_of(2)
        || std::env::var_os("ROSMO_RGB_OUTPUT").is_some()
    {
        return false;
    }
    let bytes = w * h * 3 / if hevc { 1 } else { 2 };
    device().is_some_and(|g| {
        [
            source_bytes,
            bytes,
            lut.map_or(0, |l| l.table.len() * 16),
            65usize.pow(3) * 16,
        ]
        .iter()
        .all(|&n| n as u64 <= g.limit && n.is_multiple_of(4))
    })
}
// While the CPU solves the seam, stage the same decoded frame for the GPU.
// Use only a warm slot with a completed write mapping. Cold starts, resizing,
// discrete cards and failed mappings take the normal submit path.
pub(crate) fn prepare_flow<'a>(
    history: &'a mut History,
    frame: &Frame,
    rig: &Rig,
    f: usize,
    enabled: bool,
    slot: Option<&mut VideoSlot>,
) -> &'a Flow {
    let prepare = |cache: &mut Option<Buffers>, history: &'a mut History| {
        if enabled
            && rig.projection == 0.
            && frame.id != 0
            && let Some(b) = cache
            && b.frame_id != frame.id
            && b.sizes[0] >= frame.bytes()
            && let Some(ready) = &b.remap
            && let Ok(mapped) = ready.try_recv()
        {
            b.remap = None;
            if mapped.is_err() {
                *cache = None;
                return history.at(frame, rig, f, enabled);
            }
            // Upload paired lens planes in parallel with each other and
            // the overlap solver. Each worker owns a disjoint mapped range.
            let split = frame.data.len() as u64;
            if !frame.right.is_empty()
                && split.is_multiple_of(MAP_ALIGNMENT)
                && let Ok(mut left) = b.src.get_mapped_range_mut(..split)
                && let Ok(mut right) = b.src.get_mapped_range_mut(split..frame.bytes() as u64)
            {
                let (flow, _) = rayon::join(
                    || history.at(frame, rig, f, true),
                    || {
                        rayon::join(
                            || left.copy_from_slice(&frame.data),
                            || right.copy_from_slice(&frame.right),
                        )
                    },
                );
                drop((left, right));
                b.src.unmap();
                b.frame_id = frame.id;
                return flow;
            }
            if let Ok(mut dst) = b.src.get_mapped_range_mut(..frame.bytes() as u64) {
                let (flow, ()) = rayon::join(
                    || history.at(frame, rig, f, true),
                    || {
                        dst.slice(..frame.data.len()).copy_from_slice(&frame.data);
                        if !frame.right.is_empty() {
                            dst.slice(frame.data.len()..).copy_from_slice(&frame.right);
                        }
                    },
                );
                drop(dst);
                b.src.unmap();
                b.frame_id = frame.id;
                return flow;
            }
            *cache = None;
        }
        history.at(frame, rig, f, enabled)
    };
    match slot {
        Some(video) => prepare(&mut video.0, history),
        None => SCRATCH.with_borrow_mut(|cache| prepare(cache, history)),
    }
}
pub fn try_render(r: &Render) -> Option<Vec<u8>> {
    let engine = device()?;
    SCRATCH.with_borrow_mut(|cache| {
        match engine
            .submit(r, cache, false)
            .and_then(|p| p.consume(|v| Ok(v.to_vec())))
        {
            Ok(buf) => Some(buf),
            Err(e) => {
                eprintln!("rosmo: CPU fallback: {e:#}");
                *cache = None;
                None
            }
        }
    })
}
impl Engine {
    fn init() -> Result<Self> {
        ensure!(std::env::var_os("ROSMO_CPU").is_none(), "CPU requested");
        let mut desc = InstanceDescriptor::new_without_display_handle();
        desc.backends = if cfg!(target_os = "macos") {
            Backends::METAL
        } else {
            Backends::VULKAN
        };
        let instance = Instance::new(desc);
        let adapter = block_on(instance.request_adapter(&RequestAdapterOptions {
            power_preference: PowerPreference::HighPerformance,
            ..Default::default()
        }))?;
        let info = adapter.get_info();
        ensure!(
            info.device_type != DeviceType::Cpu || std::env::var_os("ROSMO_SOFTWARE_GPU").is_some(),
            "Software adapter"
        );
        let limits = adapter.limits();
        let limit = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size)
            .min(256 << 20);
        let shared = info.device_type == DeviceType::IntegratedGpu
            && adapter
                .features()
                .contains(Features::MAPPABLE_PRIMARY_BUFFERS);
        let (device, queue) = block_on(adapter.request_device(&DeviceDescriptor {
            required_features: if shared {
                Features::MAPPABLE_PRIMARY_BUFFERS
            } else {
                Features::empty()
            },
            required_limits: Limits {
                max_storage_buffer_binding_size: limit,
                ..Limits::default()
            },
            ..Default::default()
        }))?;
        let errors = device.push_error_scope(ErrorFilter::Validation);
        let module = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("Rosmo stitch"),
            source: ShaderSource::Wgsl(include_str!("stitch.wgsl").into()),
        });
        let make = |entry| {
            device.create_compute_pipeline(&ComputePipelineDescriptor {
                module: &module,
                layout: None,
                entry_point: Some(entry),
                label: None,
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let pipeline = make("render");
        let video = make("video");
        if let Some(error) = block_on(errors.pop()) {
            bail!("{error}")
        }
        Ok(Self {
            device,
            queue,
            pipeline,
            video,
            shared,
            name: format!("{:?} · {}", info.backend, info.name),
            limit,
        })
    }
    fn buffers(&self, sizes: [usize; 3], pipeline: &ComputePipeline) -> Buffers {
        let make = |n, usage| {
            self.device.create_buffer(&BufferDescriptor {
                label: None,
                size: n as u64,
                usage,
                mapped_at_creation: false,
            })
        };
        let upload = BufferUsages::STORAGE | BufferUsages::COPY_DST;
        let src = if self.shared {
            self.device.create_buffer(&BufferDescriptor {
                label: Some("Rosmo unified source"),
                size: sizes[0] as u64,
                usage: BufferUsages::STORAGE | BufferUsages::MAP_WRITE,
                mapped_at_creation: true,
            })
        } else {
            make(sizes[0], upload)
        };
        let (out, read) = if self.shared {
            let out = make(sizes[1], BufferUsages::STORAGE | BufferUsages::MAP_READ);
            (out.clone(), out)
        } else {
            (
                make(sizes[1], BufferUsages::STORAGE | BufferUsages::COPY_SRC),
                make(sizes[1], BufferUsages::MAP_READ | BufferUsages::COPY_DST),
            )
        };
        let lut = make(sizes[2], upload);
        // Camera and grade parameters are constant across every pixel of a dispatch.
        let params = make(16 * 27, BufferUsages::UNIFORM | BufferUsages::COPY_DST);
        let flow = make(crate::flow::N * 16, upload);
        let entries: Vec<_> = [&src, &out, &params, &lut, &flow]
            .iter()
            .enumerate()
            .map(|(i, b)| BindGroupEntry {
                binding: i as u32,
                resource: b.as_entire_binding(),
            })
            .collect();
        let bind = self.device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        Buffers {
            src,
            remap: None,
            out,
            read,
            lut,
            flow,
            params,
            bind,
            sizes,
            frame_id: 0,
            lut_id: 0,
        }
    }
    fn submit(&self, r: &Render, cache: &mut Option<Buffers>, video: bool) -> Result<Pending> {
        let pipeline = if video { &self.video } else { &self.pipeline };
        let (w, h) = r.dims;
        let deep = r.frame.deep;
        let bytes = if video {
            w * h * 3 / if r.e.hevc { 1 } else { 2 }
        } else {
            w * h * if deep { 6 } else { 4 }
        };
        let compiled = crate::color::compiled(r.e, r.lut);
        let lut = compiled.as_deref().or(r.lut);
        let sizes = [
            r.frame.bytes(),
            if !video && !deep && bytes >= 2560 * 1440 * 4 && self.limit >= 3840 * 2160 * 4 {
                bytes.max(3840 * 2160 * 4)
            } else {
                bytes
            },
            lut.map_or(1, |l| l.table.len()) * 16,
        ];
        ensure!(
            w.is_multiple_of(2)
                && sizes
                    .iter()
                    .all(|n| (*n as u64) <= self.limit && n.is_multiple_of(4)),
            "Unsupported GPU buffer size"
        );
        if cache.as_ref().is_none_or(|c| {
            c.sizes
                .iter()
                .zip(sizes)
                .any(|(&current, want)| current < want)
        }) {
            *cache = Some(self.buffers(sizes, pipeline))
        }
        let b = cache.as_mut().context("GPU scratch")?;
        let mut p = [[0f32; 4]; 27];
        let e = r.e;
        let lens = e.lens(r.f);
        let (rotation, radius) = r.view();
        p[0] = [w as f32, h as f32, r.frame.side as f32, deep as u8 as f32];
        p[1] = [
            (e.format == 3) as u8 as f32,
            2. * radius / w as f32,
            r.flow.0.len() as f32,
            e.lut_strength / 100.,
        ];
        for (i, q) in [rotation, r.rig.lenses[0].rotation, r.rig.lenses[1].rotation]
            .into_iter()
            .enumerate()
        {
            for (j, v) in Mat3::from_quat(q).to_cols_array_2d().iter().enumerate() {
                p[i * 3 + j + 2][..3].copy_from_slice(v);
            }
        }
        for (i, l) in r.rig.lenses.iter().enumerate() {
            p[11 + i * 3] = [l.focal.x, l.focal.y, l.center.x, l.center.y];
            p[12 + i * 3].copy_from_slice(&l.k[..4]);
            p[13 + i * 3][0] = l.k[4];
        }
        p[17] = Grade::new(e, None)
            .gain
            .extend(1. + e.grade[1] / 100.)
            .to_array();
        p[18] = [
            1. + e.grade[2] / 100.,
            e.grade[5] / 100.,
            e.grade[6] / 100.,
            lens.curvature,
        ];
        p[19] = [
            e.tone[0] * 0.0025,
            e.tone[1] * 0.0025,
            2f32.powf(-e.tone[2] / 100.),
            e.tone[3] * 0.01,
        ];
        let (s, c) = e.tone[4].to_radians().sin_cos();
        p[20] = [s, c, lens.action, (e.tone == [0.; 5]) as u8 as f32];
        if let Some(l) = lut {
            p[21] = l.min.extend(l.size as f32).to_array();
            p[22] = l.scale.extend(0.).to_array();
            if b.lut_id != l.id {
                let table: Vec<_> = l.table.iter().map(|p| p.extend(0.).to_array()).collect();
                self.queue
                    .write_buffer(&b.lut, 0, bytemuck::cast_slice(&table));
                b.lut_id = l.id;
            }
        }
        if !r.flow.0.is_empty() {
            self.queue
                .write_buffer(&b.flow, 0, bytemuck::cast_slice(&r.flow.0));
        }
        if let Some(m) = r.motion(radius) {
            for (j, v) in m.to_cols_array_2d().iter().enumerate() {
                p[24 + j][..3].copy_from_slice(v);
            }
            p[24][3] = 1.;
        }
        p[23][3] = r.rig.projection;
        p[23][2] = e.hevc as u8 as f32;
        p[23][1] = compiled.is_some() as u8 as f32;
        p[23][0] = if r.frame.right.is_empty() {
            r.frame.p010 as u8 as f32
        } else {
            2.
        };
        let changed = b.frame_id != r.frame.id || r.frame.id == 0;
        if self.shared && (changed || b.remap.is_some()) {
            // Integrated GPUs share DRAM with the decoder. Write straight
            // into reusable storage instead of allocating a 54 MB staging
            // buffer and scheduling an extra full-frame GPU copy per frame.
            if let Some(ready) = b.remap.take() {
                self.device.poll(PollType::Poll)?;
                ready.recv()??;
            }
            if changed {
                let mut dst = b.src.get_mapped_range_mut(..sizes[0] as u64)?;
                dst.slice(..r.frame.data.len())
                    .copy_from_slice(&r.frame.data);
                if !r.frame.right.is_empty() {
                    dst.slice(r.frame.data.len()..)
                        .copy_from_slice(&r.frame.right);
                }
            }
            b.src.unmap();
        } else if changed {
            self.queue.write_buffer(&b.src, 0, &r.frame.data);
            if !r.frame.right.is_empty() {
                self.queue
                    .write_buffer(&b.src, r.frame.data.len() as u64, &r.frame.right);
            }
        }
        b.frame_id = r.frame.id;
        self.queue
            .write_buffer(&b.params, 0, bytemuck::cast_slice(&p));
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &b.bind, &[]);
            // Video groups cover one chroma row with a single halo
            // column shared across 64 output pixels.
            let (tw, th) = if video {
                (64, 2)
            } else if deep {
                (16, 8)
            } else {
                (8, 8)
            };
            pass.dispatch_workgroups((w as u32).div_ceil(tw), (h as u32).div_ceil(th), 1);
        }
        if !self.shared {
            encoder.copy_buffer_to_buffer(&b.out, 0, &b.read, 0, bytes as u64);
        }
        let index = self.queue.submit([encoder.finish()]);
        if self.shared {
            let (tx, rx) = std::sync::mpsc::channel();
            b.src.map_async(MapMode::Write, .., move |result| {
                let _ = tx.send(result);
            });
            b.remap = Some(rx);
        }
        let (tx, ready) = std::sync::mpsc::channel();
        b.read
            .slice(..bytes as u64)
            .map_async(MapMode::Read, move |v| {
                let _ = tx.send(v);
            });
        Ok(Pending {
            index,
            ready,
            size: bytes as u64,
            read: b.read.clone(),
        })
    }
}
