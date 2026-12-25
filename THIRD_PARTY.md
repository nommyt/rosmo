The DJI metadata field layout, lens projection and attitude conventions in
src/djmd.rs are based on djmd.py, stitch.py and osvcut.py from
[ezshrimps/osvcut](https://github.com/ezshrimps/osvcut/tree/140ced89dbd785fbcf6f1a339e6c78a59e8fa164),
licensed under [Apache 2.0](licenses/osvcut-Apache-2.0.txt). Rosmo implements
these in Rust with typed protobuf messages, normalized intrinsics, a different
blend window and direct sampling into the final projection.

[telemetry-parser 0.4.0](https://github.com/AdrianEddy/telemetry-parser)
reads the metadata track under the [MIT license](licenses/telemetry-parser-MIT.txt).
Its unmodified MP4 reader is available as
[mp4parse-patched 0.17.2 source](https://crates.io/api/v1/crates/mp4parse-patched/0.17.2/download)
under [MPL 2.0](licenses/mp4parse-MPL-2.0.txt).
[Prost](https://github.com/tokio-rs/prost) decodes the DJI wire format under
[Apache 2.0](licenses/prost-Apache-2.0.txt).

[Rune](https://github.com/anomalyco/rune) is MIT licensed, copyright Anomaly.
See licenses/Rune-LICENSE and licenses/Rune-NOTICES.md.
FFmpeg and any user-selected camera LUTs are external and are not distributed
with rosmo. DJI and Osmo are trademarks of DJI. This project is independent.

The optional Snow Match extension uses the stem and first depthwise layer of
[timm/mobilenetv3_small_050.lamb_in1k](https://huggingface.co/timm/mobilenetv3_small_050.lamb_in1k)
by Ross Wightman, trained on ImageNet-1k and released under
[Apache 2.0](licenses/osvcut-Apache-2.0.txt). Rosmo fine-tuned those layers,
added a projection head and folded batch normalization into the weights.
The model is distributed separately from the editor.

Variable-speed camera audio uses [wsola 0.3.0](https://crates.io/crates/wsola/0.3.0)
under the [MIT license](licenses/wsola-MIT.txt). On macOS and Linux,
[command-fds](https://github.com/google/command-fds/) passes a streaming audio pipe
to FFmpeg under [Apache 2.0](licenses/command-fds-Apache-2.0.txt). It uses
[nix](https://github.com/nix-rust/nix) under the [MIT license](licenses/nix-MIT.txt).

[rustix](https://github.com/bytecodealliance/rustix) configures local socket buffers
under the [MIT license](licenses/rustix-MIT.txt).
