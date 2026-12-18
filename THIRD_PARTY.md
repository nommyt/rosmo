The DJI metadata field layout, lens projection and attitude conventions in
src/djmd.rs are based on djmd.py, stitch.py and osvcut.py from
[ezshrimps/osvcut](https://github.com/ezshrimps/osvcut/tree/140ced89dbd785fbcf6f1a339e6c78a59e8fa164),
licensed under [Apache 2.0](licenses/osvcut-Apache-2.0.txt). Rosmo implements
these in Rust with a bounded field reader, normalized intrinsics, a different
blend window and direct sampling into the final projection.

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
