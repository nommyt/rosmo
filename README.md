# rosmo 0.4

A local, single-clip editor for dual-lens DJI Osmo 360 OSV recordings. The interface is native Rust with [Rune](https://github.com/anomalyco/rune). A wgpu compute pipeline handles projection, seam warping, blending and color processing on Metal or Vulkan. Rayon estimates optical flow and provides a CPU renderer. FFmpeg provides the media codecs. No account or cloud service is required.

## Run

### Omarchy and Arch Linux on x86-64

The archive contains the executable, a desktop entry, an icon and an optional user-local installer. Extract it, open the directory and run the following.

```sh
sudo pacman -S --needed ffmpeg wayland libxkbcommon vulkan-icd-loader
./rosmo
```

To add it to your launcher, run `./install-linux.sh`. This puts the binary under `~/.local/bin` and menu files under `~/.local/share`. Rune uses the desktop file chooser portal. If a portal is unavailable, drag a folder onto the window or pass it at launch. Use the Vulkan driver for your GPU, such as vulkan-radeon, vulkan-intel or nvidia-utils. A software Vulkan implementation alone will use the CPU renderer by default. This build targets the Arch userland used by Omarchy.

### macOS on Apple Silicon

Install FFmpeg with `brew install ffmpeg` and open the supplied `rosmo-0.4.app`. The local build is signed ad hoc. It is not notarized. The executable looks for Homebrew in /opt/homebrew/bin and /usr/local/bin before checking PATH. The editor can load the Osmo 360 D-Log M conversion LUT from an existing DJI Studio installation. The LUT is optional and is not included.

## Preview controls

| Gesture over the picture | Action |
| --- | --- |
| Left click | Play or pause |
| Right drag | Turn the view while playing or paused. Release to commit the change. |
| Wheel or pinch | Change the field of view. In 360° this magnifies the monitor up to 5× and leaves the spherical export intact. |
| Right click | Open the menu for that timecode. Add or remove a key, track here, trim, reset zoom, compare color or save a still. During a track the key command converts it to keys. |
| Left drag | Draw the selection while Track subject is armed. Otherwise turn the camera. |
| Escape | Dismiss the menu or cancel selection |

**Auto HQ** is on by default. Landscape playback uses a 1280 × 720 render and 360° uses 1536 × 768. Pausing or settling after a seek requests 1920 × 1080 or 2880 × 1440 from the original lenses after a 180 ms delay. The Full source indicator appears when that frame arrives. The decoder caches the frame for camera and color changes. A separate worker handles playback so a pending high-resolution seek can finish in the background. Turn off Auto HQ to reduce original-file reads on slower disks. Media thumbnails are requested for the selected clip and visible rows, with two workers. Keep the LRF files for faster playback.

## Edit a clip

1. Open a folder with the folder icon, import one or more OSV files, or drag them into the window. With no arguments, rosmo looks for DJI OSMO 360 in Movies and Videos. Keep matching LRF files beside their originals. A proxy is used when its dimensions and duration match. If those checks fail, rosmo decodes the original. The filmstrip shows ungraded views of the source.
2. Choose **Frame** and an aspect ratio. Drag the picture to look around while playing or paused. **Optical flow** adjusts for lens disparity at the seam. Switch to **Fixed** to compare, especially near the camera. **Horizon** levels the camera, holds the heading steady during small swings and follows sustained turns. Lock uses the initial heading. Off leaves the camera orientation unchanged. In 360° mode, an active track follows longitude only. Keep Horizon or Lock on to hold the horizon level. Choose a flat view to follow both horizontal and vertical movement.
3. Scrub, then press **I** and **O** to set the first and last included frames. Press **K** to anchor a view. With a keyframe present, moving the camera at a different frame adds a key automatically. Pan takes the shorter path across the 180° boundary. The arrows next to Add keyframe jump between keys. Removing all keys keeps the last selected framing. A playing drag previews the camera continuously and commits one edit when released. Drag diamonds in the keyframe lane to retime between neighboring keys. Drag the mint trim handles, zoom with + and − and pan with the small bar below the music lane.
4. In a flat view or 360°, find a frame where the subject is clear. Choose **Track subject** to hold that frame, then drag a rectangle tightly around a distinctive part of the subject, such as a helmet and goggles. Release to analyze in both directions, up to the clip’s in and out points. Press Escape to cancel selection. For a long recording, set I and O first to limit analysis. Leave the clip untrimmed to track the entire recording.
   - Drag either end of the blue tracking lane, or use **Start here** and **End here** at the playhead. This affects only the camera follow. The reset arrow beside these buttons restores the analyzed range.
   - Use **Camera smoothing** to trade quicker response for steadier motion. Drag the picture to adjust composition. **Hide box** hides the preview overlay. The box never appears in the export.
   - Amber segments in the blue lane indicate estimated positions. The box disappears there. Seek to a clear frame within a gap or beyond the track and choose **Reacquire subject** to draw a new box and join the sections. Check both sides of each obstruction for identity changes. A new **Track subject** analysis can replace the current track. Undo restores it.
   - **Frame → Load track** imports a .rosmotrack for the same source filename and frame count. It keeps the current grade, manual keys, trim and format. The track is adapted to the current stabilization setting. Check the correct recording is open before importing.
   - **Remove** reveals the underlying camera animation. **To keys** or K inside the track converts the follow into editable camera keys, replacing keys within that interval. To follow a subject across separate shots, convert the first section to keys before tracking the next one.
5. Choose **Color**. Apply the DJI conversion only to matching D-Log M footage, or load a 3D .cube LUT. Adjust LUT strength, exposure, contrast, saturation, temperature, tint, shadows, highlights, blacks, whites, gamma, vibrance and hue. Scroll down for the lower controls. These apply to the whole clip. Double-click a slider to reset it. Compare toggles an ungraded preview. The histogram samples the preview. Export always uses the edited grade. Choose **Presets → Save as…** to write a fresh .rosmolook file with the 12 adjustments, LUT strength and optional embedded cube. **Load** applies it to the current clip and caches the cube locally. Undo restores the previous grade. Only share presets containing LUTs you may redistribute.
6. Open **Audio**. Load a song or a video with an audio stream at the playhead. Drag the purple block to move it. Adjust music start, source trim, duration, fades and volume. Turn off the camera track to replace it, or mix the two with independent levels. Press **M** to hear the monitor mix. Music timing stays relative to the original clip when the in point changes. Keep the music file available for preview and export.
7. Click the camera icon for a 16-bit PNG, or open **Export** and choose the resolution, codec and audio. The video encoder reads the original OSV. H.264 produces 8-bit 4:2:0 and HEVC produces 10-bit 4:2:0. The mix is embedded as stereo AAC when an active track overlaps the export. Software encoding is the default. Select VideoToolbox on macOS or NVENC on supported NVIDIA Linux systems for hardware encoding. If your FFmpeg or GPU lacks that codec, select Software. Choose 360° in Frame for a 2:1 equirectangular MP4 with spherical video metadata. Larger output sizes can upscale the source. Choose a fresh filename. Existing files are never replaced. Keep the window open until rendering completes.

| Shortcut | Action |
| --- | --- |
| Space | Play or pause |
| Left / Right | Step a frame |
| I / O | Set in / out |
| K | Add or remove keyframe |
| M | Toggle preview sound via ffplay, initially muted |
| B | Compare with original color |
| Cmd or Ctrl + Z | Undo, with Shift to redo |

Edits are saved automatically per canonical source path under `$XDG_DATA_HOME/rosmo/edits` or `~/.local/share/rosmo/edits`. Source clips are opened read-only. Moving a clip changes its identifier. Save an explicit JSON copy before moving it. LUT paths are local and must exist on the target machine.

**Upgrading from 0.2 or 0.3** — Review framing before export. The new Horizon behavior can change which way an existing edit looks. Previous camera keys remain editable. Select a new box to use the adjustable tracker.

## Optional offline matching

Unzip the Snow Match pack and select **Frame → Install AI extension**. Pick Snow.rosmoext. Use AI on/off for a session or Remove to uninstall. The editor keeps one active model at a time under the rosmo data directory in extensions/tracker.rosmoext. Installing another replaces it. Existing tracks play without the model. Tracking without a model still uses local image matching.

Snow Match compares small patches near the predicted location. It was tuned on a single ski recording. It can mistake similar people for the subject and cannot locate someone who stays hidden or leaves the scene. Review the result even where the box stays visible. No frames are uploaded. The source archive includes the training instructions and extension format in training/README.md.

## Command line

```sh
rosmo "/path/to/recordings"
rosmo inspect camera.OSV > edit.json
rosmo bench camera.OSV
rosmo track camera.OSV edit.json 0 0.37 0.29 0.61 0.72 > tracked.json
rosmo install Snow.rosmoext
ROSMO_MODEL=Snow.rosmoext rosmo track camera.OSV edit.json 0 0.37 0.29 0.61 0.72 > assisted.json
rosmo guide camera.OSV guides.json Snow.rosmoext > guided.json
rosmo track-pack camera.OSV guided.json > follow.rosmotrack
rosmo preview camera.OSV review.mp4 guided.json
rosmo render camera.OSV tracked.mp4 tracked.json
rosmo render camera.OSV graded.mp4 edit.json
rosmo render camera.OSV segment.mp4 4.5 9
```

The track command takes a zero-based seed frame inside the trim followed by two opposite box corners (x1 y1 x2 y2), normalized from 0 to 1 starting at the top left of the unmagnified preview. With just x and y it uses a default box around that point. It prints updated edit JSON. The bench command samples ten 3840 × 1920 panorama frames. It reports average absolute RGB disagreement at the physical seam on a 0–255 scale, optical flow time, CPU and GPU render times excluding codecs, and CPU/GPU image differences. On a Mac it uses the DJI LUT when installed. It requires a working GPU. Set ROSMO_CPU=1 for CPU rendering and software decoding. Set ROSMO_SOFTWARE_GPU=1 to test the shader on a software adapter.

Set ROSMO_MODEL explicitly for CLI tracking. The guide command takes an array of at least two objects with increasing frame numbers. For example, use `[{"frame":0,"pan":-30,"tilt":2,"height":18,"visible":true},{"frame":60,"pan":-25,"tilt":3,"height":17,"visible":true}]`. Angles and box height are in degrees relative to the leveled initial heading. Guides separated by up to four seconds with both endpoints visible use local AI matching. Longer gaps and hidden sections use interpolated framing. Mark uncertain guides visible=false. The preview command creates a lightweight review MP4, 864 × 486 for landscape.

With no override, render uses the same saved edit as the UI. The last example overrides the saved trim with seconds from the beginning of the source, ending just before the last timestamp. JSON stores frame indexes with an exclusive end, [pan, tilt, roll, horizontal FOV] in degrees and [exposure, contrast, saturation, warmth, tint, shadows, highlights]. Format indexes 0–3 correspond to landscape, portrait, square and spherical. Level indexes 0–2 correspond to off, horizon and lock. Size is 0–2 from smallest to largest.

## Build and test

Rust 1.99 was used for this build. Rune is pinned in Cargo.toml and Cargo.lock. Use FFmpeg with ffprobe, libx264, libx265 and the AAC encoder. Preview audio additionally uses ffplay. For Mac packaging install ImageMagick and Apple's command line tools.

```sh
cargo build --locked --release
cargo fmt --check
cargo clippy --release --all-targets -- -D warnings
cargo test --release
ROSMO_MODEL=/path/to/Snow.rosmoext ROSMO_TEST_CLIP=/path/to/0055.OSV cargo test --release -- --include-ignored --test-threads=1
cargo run --release --features tooling -- --snap editor.png /path/to/clip.OSV
./packaging/macos.sh
```

The additional track_lift test uses two specific selections in the original 0055 chairlift shot. Use --skip track_lift with a different recording and --skip weights_match_torch without Snow Match. The audio test uses a temporary tone to check fade and seek timing. The opt-in media test checks cancellation, overwrite refusal, end-of-clip trimming, audio, 10-bit HEVC, spherical metadata and PNG export. The tooling build enables Rune's scripted snapshots. Headless runs suppress edit persistence.

## Scope of this build

The reference camera recorded two 3000 × 3000 HEVC streams at 29.97 fps. Other camera models and firmware layouts may differ. The implementation uses factory lens parameters and per-frame attitude. Optical flow matches the two lenses along epipolar lines in the overlap, aggregates costs in both directions around the seam and refines the displacement near the minimum before warping each lens toward the midpoint. A moving seam favors areas where the lenses agree, with a narrow blend to reduce double edges. Consecutive frames share motion-compensated seam history. Seeking resets this history, so an isolated frame may differ slightly from continuous playback. Watch for residual ghosting, shimmer, exposure differences and distorted close objects. Proxy resolution can affect flow, so check HQ or a short export. Playback can skip preview frames and audio monitoring can lag. VideoToolbox decoding is enabled for the original on macOS. Large exports can require substantial RAM. Multi-clip sequences, multiple music lanes, semantic object detection and HDR mastering are outside this build.

See THIRD_PARTY.md for the field mapping reference, licenses and credits.
