# Rust libraries for Rosmo

## Integrated in 0.18

- [wsola](https://crates.io/crates/wsola) stretches stereo camera sound at 48 kHz. Each 10 ms output block advances by the source distance covered by the speed curve. A second stage handles peaks above 4×. Rosmo keeps the FFmpeg tempo filter for constant speed.
- [command-fds](https://crates.io/crates/command-fds) passes one pipe to FFmpeg for the camera mix on macOS and Linux. The encoder can read video on standard input and variable-speed audio on a separate descriptor without intermediate files.

## Integrated in 0.8

- [telemetry-parser](https://github.com/AdrianEddy/telemetry-parser) reads the first metadata track of a DJI OSV or LRF through its Rust sample reader. This avoids launching FFmpeg for normal telemetry extraction. Rosmo retains the existing FFmpeg demux fallback when the native path fails. It still uses ffprobe for video stream properties.
- [prost](https://docs.rs/prost/latest/prost/) decodes the camera packets. The small typed schema in `src/djmd.rs` replaces Rosmo’s handwritten protobuf wire reader. Rosmo keeps the projection, pose convention and stabilization logic shared by Metal, Vulkan and the CPU renderer.
- [wgpu](https://wgpu.rs/) continues to run projection, grading and output packing. A common two-slot writer in `src/media.rs` handles single clips and sequences. It keeps one mapped frame through repeated output frames and recycles a slot after FFmpeg consumes it. Readback still crosses a process boundary.

## Candidates for the next performance experiment

| Tool | Fit | Decision |
| --- | --- | --- |
| [ffmpeg-next](https://docs.rs/ffmpeg-next/latest/ffmpeg_next/) | Rust bindings to FFmpeg libraries. | First candidate for an optional in-process decoder. Profile dual HEVC streams, hardware surfaces, P010 row pitch and seek latency on Metal and Vulkan. Verify both deployment targets before requiring shared libav libraries. The [upstream repo](https://github.com/zmwangx/rust-ffmpeg) describes maintenance mode. |
| [video-rs](https://github.com/oddity-ai/video-rs) and [rsmpeg](https://github.com/larksuite/rsmpeg) | Higher-level video API and lower-level FFmpeg bindings respectively. | Check hardware-frame access and version compatibility with the installed FFmpeg before swapping decoders. Converting both lenses to 8-bit RGB first would discard the current precision advantage. |
| [GStreamer Editing Services](https://gstreamer.freedesktop.org/documentation/rust/stable/latest/docs/gstreamer_editing_services/) | A timeline engine with Rust bindings. | Revisit for multi-layer editing. It adds native runtime and plugin requirements. The existing CLI and GUI already agree on frame ranges, tracking, revisions and transitions. |
| [RTen](https://github.com/robertknight/rten) | Rust ONNX inference for optional local tracking. | Compare a compact re-identification model against the existing Snow Match extension on occluded and clear frames before changing the model format. Measure reacquisition errors as well as inference time. |

These candidates were reviewed, not benchmarked. The decoder experiment should compare a fixed output resolution, codec, source range, audio and grade. Include CPU time, memory use and frame accuracy in addition to elapsed time.

## Reproducing checks

Use a dual-lens recording with a matching LRF beside it. The metadata test compares the native and FFmpeg pose paths and checks the exact decoded data of selected frames against sequential decoding. The monitor test times six volume changes with a fresh reader and with a retained reader and compares every output byte.

```sh
export ROSMO_TEST_CLIP="/path/to/input.OSV"
cargo test --locked --release --lib native_djmd_matches_ffmpeg -- --ignored --nocapture
cargo test --locked --release --test sequence monitor_reuse -- --ignored --nocapture
cargo test --locked --release --test sequence retimed_camera_audio_preserves_pitch -- --ignored
```
