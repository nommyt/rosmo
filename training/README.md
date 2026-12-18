# Snow Match for rosmo 0.4

Install Snow.rosmoext via Frame → Install AI extension. Draw a box on a clear frame and check the tracking lane for gaps. This optional local model scores candidate patches near the expected subject location. Rosmo runs it directly in Rust on the CPU. No Python installation or online service is needed for editing.

## Origin and changes

Weights are distributed under Apache 2.0. The included Apache license text also covers the upstream checkpoint. The starting point was Ross Wightman’s [MobileNetV3 Small 0.5](https://huggingface.co/timm/mobilenetv3_small_050.lamb_in1k) trained on ImageNet-1k. We retained the stem and first depthwise convolution, trained both layers and normalization parameters with a new 24-dimensional projection, and folded normalization into the convolution weights. The head returns a unit vector for a 17 × 17 RGB crop. The host compares vectors with a dot product.

## Evaluation limits

Training used local crops of one skier and nearby distractors from one Osmo 360 recording. Frames 3000–3660 and frames from 12000 onward were reserved for evaluation. With a random projection head the model selected the positive in 22 of 104 five-way comparisons. After 12 epochs it selected 86. Some groups share frames. This measures local ranking within that recording. It cannot establish identity through long absences or predict accuracy on other footage. No training images or user recordings are included in the model pack.

## Train a pack with your own data

The source archive includes train.py. The CPU run used PyTorch 2.16.0, NumPy 2.5.5 and safetensors 0.8.0. Obtain model.safetensors from the linked model card. The script checks the checkpoint hash. Use numpy.savez to create pairs.npz with train and test arrays of uint8 RGB crops shaped N × K × 17 × 17 × 3. Each group starts with a reference and the same subject in another frame, then K−2 distractors. Split by recording or time before forming pairs. For the ski experiment K was 6. The positive was 15 to 90 frames away. The four distractors came from neighboring crops to either side. Use separate evaluation footage when training for wider distribution.

    python train.py model.safetensors pairs.npz Snow.rosmoext

The script prints the held-out scores and the first five embedding components for a normalized zero input. The Rust weights_match_torch test uses the specific values from the supplied Snow Match pack.

## Extension format

Each file starts with a one-line UTF-8 JSON header terminated by LF in the first 4096 bytes. Fields are api (1), capability, name, bytes and sha256. The last two describe the payload following LF. SHA-256 checks integrity. It does not authenticate a publisher. Only install files from trusted sources.

* tracking.embedding.v1 uses a .rosmoext payload of 10,232 little-endian float32 values, ordered as the weights and biases of the stem, depthwise convolution and linear projection. The architecture and execution are fixed by the host.
* color.look.v1 uses a .rosmolook UTF-8 JSON payload with grade (7 values), tone (5), strength (0–100), and cube (text or null). The editor validates the cube and caches it by content hash.

New tools can add a versioned capability and host decoder in src/extensions.rs. Unknown capabilities are rejected. Packs cannot contain executable plugins or supply a network endpoint.
