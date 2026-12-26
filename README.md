# rosmo 0.27

A local editor for projects of DJI Osmo 360 recordings and conventional videos. Edit individual sources and assemble them into a project timeline. The interface is native Rust with [Rune](https://github.com/anomalyco/rune). A wgpu compute pipeline handles projection, seam warping, blending and color processing on Metal or Vulkan. Rayon estimates optical flow and provides a CPU renderer. FFmpeg provides the media codecs. No account or cloud service is required.

## Find a tool

Choose **Help → Rosmo Guide** or **Help → Keyboard Shortcuts** in the macOS menu bar. Use **Guide** on the toolbar, F1 or Command + / on Mac and Ctrl + / on Linux. Search chapter names and text, select a result and scroll the article. Escape returns to your edit. The built-in chapters include the editor manual and the headless workflow. Use `rosmo agent guide` in a terminal to list them.

## Match color between shots

In Sequence, select the destination shot and open **Clip → Shot color**. Use **Copy color from previous** or Command + G on Mac and Ctrl + G on Linux. This copies color management, LUT reference and strength, grade and tone. The camera, tracking, speed, trim and sound stay independent. Check that both recordings use the same input profile. Adjust exposure in tenths of a stop, the six remaining controls in steps of two and LUT strength in steps of five percent. Play the join to check both sides.

Use Command or Ctrl + D to duplicate a shot. The new copy follows the original and keeps its outgoing transition. Move, reframe or grade the copy separately. Up and Down navigate shots. Press S at the playhead to split. Press Delete to remove the selected shot from the sequence.

## History and recovery

In Sequence, open **History** or press Command or Ctrl + Shift + H. The top action in each stack is the next change. Select Undo or Redo, or use Command or Ctrl + Z with Shift for Redo. Done or Escape closes the panel. Use Reload after an agent edits the timeline. Editing after Undo clears the redo branch.

The sequence and each agent project file have independent local history beside their documents. Save the hidden history directories with the project to retain up to 50 changes within 256 MiB per document. Snapshots contain edits and references. Keep the original files, songs and LUTs available. Changes from before this upgrade appear as the starting state when you first edit. The single-clip editor has its own session undo and autosave. Save a .rosmo copy for a separate agent workflow.

## Stitch and stabilize a ride

At each point on the seam, Rosmo applies a local alignment correction so a nearby object can move independently of the trees behind it. Optical flow steers the seam away from narrow branches even when both sides have the same background. It estimates exposure at two scales. Broad differences guide alignment across the lenses. A shorter filter corrects the brightness step when a turn takes the seam from snow into trees. Rosmo limits that correction around isolated branches. Check the result in motion around nearby helmets and poles, where each lens can see different parts of the scene.

In **Clip editor → Frame**, choose **Optical flow** and **Smooth** for a ride with broad changes in direction. Smooth gives extra weight to the ends of turns when the camera slows down. It suppresses sudden head movements and limits lag on fast spins. Use **Horizon** for a more immediate response to steering or **Lock** for a fixed compass direction relative to the first frame. Choose **Smooth** before saving a gyro view to reuse that response on the next ride. Check tree edges and nearby subjects in a short full-resolution export. Use **Fixed** to compare a difficult seam. Existing Horizon projects keep their original heading behavior.

Smooth checks the heading 100 ms before and after each potential reversal. A pause between two movements in the same direction gets less weight than a change of direction. Smooth uses a raised cosine window over unwrapped heading. Rapid glances get less weight in the long window so they have less effect on travel direction. The filter checks 200 ms on either side of a pause to tell a pause during a turn from small motions while standing still. It follows turns with about 0.54 seconds of delay and limits lag in fast spins. Gravity correction still uses the current frame. Smooth edits and saved views from earlier versions pick up the new response when rendered again. Recheck the board position and any local fixes before delivery. The other stabilization modes keep their previous paths.

At the moving lens boundary Rosmo refines both components of displacement together. Rosmo now samples brightness across the whole overlap strip and limits how much isolated edges can shift the brightness of neighboring snow. This helps when a branch, sleeve or board edge crosses the cut diagonally. It cannot recover a surface hidden from both lenses. Check the original-resolution result and compare Fixed if an object passes very close to the camera.

## Reuse a view on the next ride

1. In **Clip editor → Frame**, park the playhead on a good frame of a reframed Osmo recording. Use **Gyro view → Save…** to make a `.rosmoview` file. It holds the camera angles, field of view, lens curvature, aspect ratio and any manual camera keys within the trim. It contains no video, source paths, color grade or gyro samples.
2. On another Osmo recording, use **Angle** for a new ride. The view follows the new clip’s stabilized heading. It works best when the camera mount faces the same way. A different mount may need a pan adjustment. The alternative **Path** fits the saved keyframe times to the new trim, which is useful for repeating a planned camera move. It does not recognize turns or falls. The load buttons are available on clips without camera keys or tracking. Saving during subject tracking captures the angle only.
3. For a fall or a seated section, pause on the moment you want to reframe and choose **Fix here**. Adjust the center key with the camera controls or drag the preview. Rosmo puts return keys up to two seconds on each side. Drag the outside diamonds to lengthen or shorten the correction. Add another key inside the interval to hold the adjusted view longer. Nearby keys take precedence. Undo reverses each step.

The view uses the DJI orientation recorded in the OSV. A saved Lock or Off angle is converted relative to the stabilized forward direction at capture. Loading restores Smooth for a view saved in Smooth mode. Other views use Horizon on the destination. Use a separate color preset for LUTs and grading.

## Bank into turns

Use **FPV bank** in the clip Frame panel or the sequence Camera panel. Start around 35–45% on a snowboard run. A right turn lowers the right side of the virtual camera. Turn the amount down to zero for a level horizon. A manual roll key adds to the automatic roll. The effect fades near vertical views and is off for 360 panorama output.

With **Smooth** or **Horizon**, turns come from the recorded heading plus camera moves and subject tracking. With **Lock** or stabilization off, only reframing drives the effect. A short window on both sides of the current source frame smooths the turn. A saved gyro view carries the amount to the next ride and uses its own heading. For a crash or a stationary section, split the shot in Sequence and turn off banking on that section.

## Snowboard POV

For the 0014 framing, select **Smooth POV → Action wide** before **Auto tilt**. Action wide is an optional 16:9 lens shape calibrated against the 0014 Studio export. It varies compression across both axes to keep the center wide and reduce stretching near the corners. The field of view control shows the base angle before that adjustment. The effect fades to zero at zero curvature. **Standard** restores the original projection. The setting travels with saved views and stays inactive in portrait, square and panoramic exports.

Open a 360 clip in **Clip editor → Frame** and set the in and out points. **Rider POV** sets a wide 16:9 lens aimed forward and down, with horizon stabilization. **Smooth POV** pairs the smoother gyro response with a stereographic lens, 170° horizontal field of view and −47° pitch. Auto tilt uses Smooth POV when Smooth is selected and Rider POV otherwise. Adjust the field of view up to 175° and use **Wide-angle curvature** to change edge distortion. At 0% straight lines stay straight. At 100% the lens uses stereographic projection. Older edits start at 0%. Use Rosmo 0.9 or later to reopen a curved lens edit.

For dual-lens Osmo footage, **Auto tilt** starts from the same preset and analyzes just the trim. It aims to put the leading edge of a dark snowboard 71% down the image. It follows the camera’s smoothed heading through turns and adjusts only tilt. It works best with the camera facing forward, the board near the lower center and clear snow behind it. Gloves, shadows, white boards and sustained obstructions can cause misses. Check sharp bumps in the preview and drag or adjust the generated keyframes as needed. Undo removes the pass. The timeline fits dense keyframes to the trim. Use − and + to zoom. Thumbnails update after scrolling stops and show the visible range at a fixed viewing angle without grading. POV actions are available before adding camera keys or subject tracking.

## Edit captions and titles

Place one or more shots in **Sequence**. Press **C** or click **CC**. Seek to a gap, choose **At playhead**, type a title or subtitle and click **Add caption**. A new cue lasts up to 2.5 seconds and stops before the next cue. To correct a line, select it in the list or on the lane, edit and save.

- Drag the middle of a cue to move it. Drag either end to trim. The edges snap to shot boundaries, markers, neighboring cues and the playhead. Use the frame buttons for fine changes. **Out** includes the current frame.
- Split a cue to change wording partway through a shot. Text stays on the sequence clock across transitions, freezes, cuts and speed edits. If you rearrange shots, review the timing again. Shortening the sequence keeps later cues in the project.
- Choose Box, Edge, Gold, Title or Mono. Adjust the size and vertical position, or use **Style all**. Check portrait framing after switching aspect ratios. Fonts wrap to the output width and may vary across platforms. Use simple left-to-right text on Linux.
- Import plain UTF-8 SRT into free space or type lines manually. Rosmo does not transcribe speech. Export SRT for a separate timed text file. SRT carries timing and words only.

Visible captions appear over the assembled picture in preview, stills, review sheets and flat video exports. **Hide** leaves the cues editable. For 360° output, use **Export SRT** separately so the player can keep subtitles in view when the viewer turns.

## Reframe a sequence shot

Open **Sequence → Camera**. On OSV shots the numbered stitching panel switches between Fixed and Optical flow. Choose Off, Horizon, Lock or Smooth for that shot. Each shot keeps its own settings, including after a split. Changing the gyro mode projects tracked subjects into the new view. Manual keyframe angles stay relative to the selected mode.

The inspector follows the shot under the playhead. At a transition select the clip you want to adjust. These edits belong to that occurrence of the recording. Other copies and the original clip edit stay unchanged.

- Drag the picture to look around. Scroll or pinch to zoom. Use the sliders for pan, tilt, roll and field of view. A drag previews the view while the movie continues playing and writes one key at release. A drag across a cut is discarded. For a moving shot, anchor the starting view with **K** before changing the angle later. A single key holds across the shot.
- **K** adds or removes the current key. Drag a diamond on the camera lane to move it inside its trim without crossing another key. Use **[** and **]** to jump between keys, or zoom the timeline to separate nearby diamonds. Retimed shots can skip source frames, so the lane shows each key at the closest displayed frame.
- **Fix here** adds return points up to two seconds away. Change the middle key to reframe a short section. An existing eased move may require editing the existing keys instead.
- Open **Camera moves** to push in, pull out, pan, tilt, roll, orbit or flip over the sky. Tilt up rises from the ground to level. Sky flips look up, spin and finish facing back. CW and CCW choose direction. Orbit and sky flip use several linear keys to preserve a continuous turn through 360°. Leave easing on Linear for these moves to avoid a pause at each key. Adjust the diamonds to retime the effect.
- In **Clip editor → Frame → Camera moves**, the same presets cover the current trim. Begin with a clean camera path and a reframed output. Use a 360 source for full rotations. A flat video can show black outside its recorded view.
- To start tracking from the sequence, pause on a clear frame outside a transition. In **Camera** choose **Track subject** and draw a box in the monitor. Analysis runs in both directions across the shot trim. Use **AI on** if you have installed an extension. **Replace track** starts over from a new box. Undo restores the previous track. Other timeline edits during analysis discard the pending result.
- For a tracked shot, choose **Both**, **Pan only** or **Tilt only**. Pan only holds the manual tilt, useful when someone moves over bumps. Tilt only leaves the manual heading intact. Drag the ends of the blue Subject track lane or trim the follow range at the playhead and adjust smoothing and the time spent easing into and out of the range. **Next** beside an estimate jumps to a span where the tracker filled in motion. Show the box for a visual check. The source clip retains its original track.
- For a tracked shot choose **Convert all tracks to keys** to sample the path every five source frames. This removes tracking from the sequence snapshot. Undo restores the track. Use a flat output aspect ratio to edit camera keys.

Straight splits of the same recording at the same speed share the running decoder and optical flow history. The renderer applies each shot's own camera and color settings. Camera audio runs continuously across compatible cuts at equal volume.

## Mark moments and cut highlights

Press **P** as the video plays. The flag beside the transport opens **Markers**. Comma and period jump to the previous and next flag. Click a flag, type a name, choose a color and press **Save marker**. Drag a flag to move it, with snapping near the playhead, other flags and cuts. Camera keys snap to flags. Choose **Remove** to delete the selected flag. The clip preview’s right-click menu also adds a marker.

- A **clip marker** belongs to a source frame. Adding the clip to a sequence copies its current markers with the rest of its edit. Changes to the original after insertion stay in the clip editor.
- In Sequence use **Shot** to mark the picture under the playhead, including during playback. Shot flags move with the shot and follow speed ramps, trims and splits. A skipped frame appears at the closest displayed sample. Duplicated shots can be edited independently.
- Use **Timeline** for an absolute cue such as a beat. This is the default in Sequence. Cues stay in place across picture edits. Cues beyond a shortened sequence return if the sequence grows again.

To build a rough cut, put shot flags on the moments to keep. Position the playhead on the shot, choose **All shot marks** or the selected color, then set **Before** and **After** in source seconds. **Keep cuts** replaces that shot with editable highlights in source order. It combines touching ranges, preserves the camera, speed, color and subject paths, and keeps transitions to neighboring shots when there is enough material. Detached audio layers stay at their original times. Undo restores the whole shot. Use Rosmo 0.25 or later for marked projects.

## Review tracking gaps

In **Markers**, choose **Review tracking gaps** for all tracked shots. You can also open it from Subject tracking. Sort estimated intervals by duration or time, then select a row. Times refer to the current editor’s clock. The source frame numbers identify the original samples. **Play context** plays a short window around the midpoint and returns to it. Scrub to a clear frame within the interval. Choose **Correct position** for a local adjustment or **Reacquire** to search the interval, then draw the subject box.

These intervals are positions estimated between matches or from the existing path. A nonzero confidence can still refer to the wrong person. Review the pictures, especially after an occlusion. A speed change can repeat or omit a source frame. The sequence list counts only estimates actually shown.

## Preview and export transitions

Select the outgoing shot in **Sequence → Clip**. Choose a transition, then adjust **Overlap** in output frames. **Play transition** starts up to 0.8 seconds before the overlap, plays through it with the current audio setting and returns to the middle. Space stops the preview early.

The 360° camera transitions move both views before projection. Whip pans through a full turn and Spin rolls the frame. Zoom changes the field of view. Planet and Tunnel meet at a stereographic view of the ground or sky. Start with about a second for a rotation. For a continuous move, use overlapping trims of the same recording and match the views at the join. Dissimilar shots can still double during the short crossfade. Flat video can show black outside its recorded field. Choose a standard transition for panorama output.

The move follows sequence time even in slow motion. It layers over subject tracking, gyro banking and clip effects without writing camera keys. The GPU only projects both shots in the middle of the move. Both decoders keep their own seam history throughout.

During a dip to white or black, Rosmo renders only the visible shot. It keeps decoding and aligning the hidden shot so the seam stays steady as it fades in. For dissolves and spatial transitions, GPU export uses an extra reusable buffer during the overlap to process the incoming shot while the outgoing image finishes. Straight cuts keep the normal two-slot export pipeline.

## Switch subjects in one shot

1. Track the first subject. In **Frame** or **Sequence → Camera**, pause where the second subject should take over. Click **Split here** in Subject tracking. The recording stays in one piece.
2. The playhead now belongs to the second section. Choose **Replace track** and draw a box around the new subject. Each section has its own smoothing, follow axes, offset and ease duration. Use **Prev** and **Next** beside the subject number to jump between them.
3. If the sections touch, choose the transition on the incoming subject. **Smooth** eases the pan at both ends, **Linear** blends at a constant rate, **Cut** switches immediately and **Manual** returns through the keyed camera. Direct pans follow the shorter longitude arc. Their duration on each side is limited by the shorter easing setting and a third of the shorter section. Zero ease gives a cut.
4. For a gap, drag either end of a blue section inwards. Add manual keys in the gap or choose **Add subject** there to analyze the available interval. **Reacquire subject** instead extends the nearer existing path. The lane follows the playback speed, while the source positions stay fixed.
5. **Remove** affects the selected section. Undo restores it. A split partitions the available samples, so undo the split to recover the original full handles. If a target becomes obscured, analysis can finish short of the requested boundary. Inspect both ends before export.

Only one subject drives the camera at a time. Keep projects with multiple paths in Rosmo 0.21 or newer. Earlier versions can lose extra sections when saving.

## Repair a subject track

Open **Frame** on a clip or **Camera** on a timeline shot. Drag the strip to inspect the path. Amber shows where Rosmo estimated the subject’s position. **Prev** and **Next** jump to gaps that are visible outside transitions. The duration beside them counts estimated source time.

- **Correct position** lets you redraw the box at one frame. The correction fades out in both directions over **Repair radius**. Only the selected frame gains a confirmed position.
- **Retrack section** searches again inside that radius, up to 30 seconds on either side. Rosmo keeps earlier matches wherever the new pass has only an estimate.
- **Reacquire subject** searches an estimated gap or extends the track toward the clip edge. Check identity before accepting a match, especially around trees and passing riders.
- If the subject disappears behind someone, select a clear frame and click **Mark before occlusion**. Seek to a clear match after the obstruction and choose **Bridge to here**. This replaces all intervening positions with estimates along the shorter arc between those two directions. Correct either endpoint first if necessary.

While drawing a new box, use **Look wider**, right-drag around the sphere and scroll to zoom. Drag with the left button to select. The search view leaves the camera keys and effects intact. Undo restores the previous track. Smoothing can affect framing just outside a repaired section.

## Camera effects

Open **Frame → Camera effects** for one recording or **Camera → Camera effects** on a timeline shot. Pause and hover over a preset to see its peak on the current frame. Click to place a three-second pulse, shortened to fit the available space. Clicking another preset inside an effect changes its look and preserves its timing. The camera still follows your keys, tracked subject and gyro bank underneath.

Try **Tiny planet** on a snowboard run, **Sky tunnel** on a lift, or a twist to spin through the reveal. Use 360° footage for these projections and wide turns. **Punch in** tightens framing on a tracked rider. **Pull wide**, rolls and whips can emphasize a turn. Panorama export skips camera effects.

Drag the gold block on the timeline to move it, or drag its ends to trim. The inspector strip seeks within one shot. **Set in** and **Set out** include the displayed frame. **Pulse** returns to the original framing. **In** builds to the effect, **Out** starts at its peak, and **Hold** keeps it steady. Use In and Out on opposite sides of a cut. Adjust strength, play from the start or remove the effect independently of the underlying camera. Timing follows the original recording through speed changes, trims and splits.

## Edit keyframe ranges

Open **Frame → Keyframe range** on a clip or **Sequence → Camera → Keyframe range** on a shot. **Shift K** opens and closes this tool. The small strip spans the source trim. Drag across diamonds to select consecutive keys or click one to seek. **Set first** and **Set last** use the key nearest the playhead. **Play selection** previews the move and returns to your previous position.

- Drag any gold key on the main timeline to move the selection together. The group stops before other keys, the trim or a subject track. Release to record one undo step.
- **Move to playhead** places the first selected key at the current frame. **End at playhead** keeps the first key in place and stretches or compresses the timing to the playhead. Leave enough frames for each key.
- **Reverse** runs the camera move backward while the video continues forward. Curves reverse with the move. A reversed Hold becomes a Jump that cuts immediately after the starting key. For an exact 180° pan, the sign of the yaw change now chooses the direction. Review older edits with half-turns before exporting.
- Copy or cut the selection, seek to free space in this or another shot and paste. The camera clipboard lasts for this app session. While the panel is open, use Command on Mac or Ctrl on Linux with A, C, X and V for select all, copy, cut and paste. Delete removes the selected keys. **Escape** closes the panel.

Copies include angles, field of view and the curves between keys. The destination keeps its footage, lens model, stabilization, subject paths and effects. Rosmo converts the source timing to the new frame rate. A speed ramp can change the output duration. Check framing after an aspect ratio change. Select keys inside a single manual section between tracks. A paste into occupied space leaves the edit unchanged.

## Shape the motion between two keys

Click the line between the camera diamonds. In **Frame** or **Sequence → Camera**, open **Motion curve**. The left key owns the move, so at a key you edit the move that starts there. The graph shows time along the bottom and progress toward the next camera angle up the side. A steep line means fast camera movement. **Play this move** previews the interval and returns to the playhead.

Choose **Smooth**, **Linear**, **Ease in**, **Ease out** or **Hold** for one move. **Fast ends** slows in the middle. **Glide** rounds off the start and finish of a nearly steady pan. Drag either blue handle to customize the curve. For a held cut choose a moving preset first. Release to save one undo step. **Default** removes that move’s override. Changing **Default keyframe easing** leaves overrides in place.

The timeline draws each source curve between its keys, with the active interval in mint. The shot’s speed ramp still controls when each source frame appears. Dragging a key moves its outgoing curve. Adding a key inside a custom move gives both intervals the same curve. Removing a key removes its outgoing curve. A saved gyro path carries the curves to the new trim. At a trim that cuts through a move, the saved style runs between the clipped endpoints. Use Rosmo 0.23 or newer to preserve these edits.

## Speed and camera motion

**Sequence → Clip → Speed** retimes the selected segment from 0.25× through 8×. For a gradual change open **Sequence → Clip → Speed curve**. Pick Ramp up, Ramp down, Highlight, Rush, Montage or Pulse. Highlight slows the middle of the shot. Use the graph to line up that interval with a turn.

- Click to add a point. Drag horizontally to change its source frame or vertically to change speed. The horizontal axis spans the source trim. Each vertical grid step doubles the speed.
- Use the point selector and **Go to point** to check the framing. Adjust the source frame one frame at a time and speed in 0.05× steps. The two end points stay on the trim boundaries.
- Release to save one undoable change. **Done** closes the graph. **Reset** returns to constant 1×. A split keeps the timing on both sides. Trimming reveals or hides points. Editing a trimmed curve starts a new path for that shot.

Tracking, stabilization and camera keys stay in source time. Camera sound follows the speed with pitch correction. At extreme speeds fast transients can smear or repeat. Music stays on the sequence clock. Check transitions and music placement after a change. Slow motion repeats frames when the recording rate is insufficient. Use Rosmo 0.18 or later to reopen a sequence with curves.

**Default keyframe easing** controls camera moves without a local override. Choose Smooth for a gentle start and stop, Linear for constant speed, In to accelerate, Out to decelerate or Hold to cut at the next key. **Camera motion blur** samples the virtual pan, tilt, roll and zoom five times inside the same video frame. Try 90° for a subtle effect or 180° for a longer trail. A stationary camera path, Hold and Off use one sample. This effect cannot reconstruct motion of an independently moving subject. Both controls are available in the clip editor and the sequence inspector. The defaults preserve older projects. Use 0.8 or later to reopen a project saved with these fields.

## Automation

Run `rosmo agent schema` for the headless JSON interface. See the [agent guide](AGENT_GUIDE.md) for creating projects, reviewing contact sheets, tracking, grading, revision checks and background exports. The GUI and CLI share the same Rust library in src/lib.rs. The video, media and GPU modules handle sampling, decoding and delivery. The track, guided and flow modules analyze motion. The color module builds shared display transforms. The project module manages explicit edit documents. See [Rust library choices](RUST_TOOLING.md) for the media and tracking dependencies.

## Run

Choose the installation chapter for your platform. Open a folder from Projects or pass its path on the command line. Press F1 for this offline guide, or choose Help → Rosmo Guide on macOS.

### Omarchy and Arch Linux on x86-64

The archive contains the executable, a desktop entry, an icon and an optional user-local installer. Extract it, open the directory and run the following.

```sh
sudo pacman -S --needed ffmpeg wayland libxkbcommon vulkan-icd-loader fontconfig freetype2 ttf-dejavu
./rosmo
```

To add it to your launcher, run `./install-linux.sh`. This puts the binary under `~/.local/bin` and menu files under `~/.local/share`. Rune uses the desktop file chooser portal. If a portal is unavailable, drag a folder onto the window or pass it at launch. Use the Vulkan driver for your GPU, such as vulkan-radeon, vulkan-intel or nvidia-utils. A software Vulkan implementation alone will use the CPU renderer by default. This build targets the Arch userland used by Omarchy.

### macOS on Apple Silicon

Install FFmpeg with `brew install ffmpeg` and open the supplied `rosmo-0.27.app`. The local build is signed ad hoc. It is not notarized. The executable looks for Homebrew in /opt/homebrew/bin and /usr/local/bin before checking PATH. The editor can load the Osmo 360 D-Log M conversion LUT from an existing DJI Studio installation. The LUT is optional and is not included.

## Folder projects

- **New project** creates `~/Documents/Rosmo/<name>`. Use **Change** first to choose another parent. **Import** or drop files to link them without duplicating footage.
- **Open folder** or drop a directory to use it directly. Rosmo lists OSV, MP4 and MOV files at its top level. Use **Projects** to switch folders. Recent counts reflect the last open. **Hide** only removes the shortcut.
- The folder icon beside the project name reveals it in Finder or the Linux file manager. The circular arrow rescans the directory. An unplugged drive can make a linked clip unavailable. Reconnect and rescan.
- **Export MP4** and the camera button save directly beside the project’s media, including when the source lives elsewhere. Outputs use `clip-rosmo.mp4` and `clip-<frame>.png`. Collisions add `-2`, `-3` and so on. The scanner skips MP4s with that export suffix. Use Import to include one deliberately.
- OSV uses calibrated stitching and camera motion. Single-stream 2:1 MP4 and MOV are treated as stitched 360° video. All other single-stream shapes use a flat 100° camera view. Zooming out or turning past a flat image exposes black borders. These clips have no OSV lens or IMU correction. Keep flat originals in their intended orientation and check the framing before export.

## Make a multi-clip sequence

Open a folder, then choose **Sequence** or drag a Media tile down to the timeline. Each project has one sequence saved in `.rosmo/timeline.json`. Opening a project with a sequence restores it.

1. In **Clip editor**, set the framing, tracking, grade and trim. In **Sequence**, click a Media tile to append a snapshot or drag it to an insertion point. You can use the same recording several times. Later source edits stay separate. Adjust camera keys directly in **Camera**. To import a new source grade or tracking analysis, replace the snapshot by removing and adding the segment again.
2. Drag a clip’s center to change its position. Drag either edge to trim. The inspector also moves each source boundary one frame at a time. The out frame is exclusive. Move the playhead on the ruler, then press **S** to split the selected clip. Zoom with + and − and drag the bottom bar to pan. Undo and redo are available during the editing session.
3. Select the outgoing clip and choose a transition. Cut keeps every frame. Fade crosses between images. Black and White dip through a solid color. Slide moves both pictures horizontally. Wipe and Right reveal the next shot from opposite sides. Down, Split, Slant and Iris reveal it from above, from the center, diagonally or through a growing circle. Set overlap in output frames. Music continues across joins and camera audio crossfades. Leave at least one frame between incoming and outgoing overlaps.
4. In **Audio**, add music at the playhead, or choose **Clip → Detach clip audio** to carry the sound of a shot across a cut. Per-source external music stays in the clip editor. The **Clip** tab controls camera audio for each segment. **Space** plays or pauses, **M** toggles monitoring.
5. Pick the canvas, resolution, codec, encoder and quality in **Output**. **Export sequence** creates one numbered MP4 in the project directory. The first clip sets the frame rate. Each clip plays at its chosen speed and is sampled at the timeline frame rate. The 1440p landscape monitor and full-resolution export use the same frame map. Export renders directly from the originals and encodes the result once. It requires the original videos, LUTs and music to remain accessible.

**Reload** reads changes saved by an agent. Concurrent saves check the timeline revision. An export uses the sequence as it was when the job started. See [the CLI guide](AGENT_GUIDE.md) for batch edits and background jobs.

## Preview controls

| Gesture over the picture | Action |
| --- | --- |
| Left click | Play or pause |
| Right drag | Turn the view while playing or paused. Release to commit the change. |
| Wheel or pinch | Change the field of view. In 360° this magnifies the monitor up to 5× and leaves the spherical export intact. |
| Right click | Open the menu for that timecode. Add or remove a key, track here, trim, reset zoom, compare color or save a still. During a track the key command converts it to keys. |
| Left drag | Draw the selection while Track subject is armed. Otherwise turn the camera. |
| Escape | Dismiss the menu or cancel selection |

The **Source** button switches between original-lens playback and a lighter proxy mode. **Auto 4K** refines the image after about 65 ms at rest in source mode or 180 ms in proxy mode. The pixel readout is the render size. The pane scales to the available screen space. The source and lens field of view limit real detail.

| Format | Original playback | Paused detail | Optional proxy |
| --- | --- | --- | --- |
| 16:9 | 2560 × 1440 | 3840 × 2160 | 1280 × 720 |
| 9:16 | 1440 × 2560 | 2160 × 3840 | 720 × 1280 |
| 1:1 | 2048 × 2048 | 2880 × 2880 | 864 × 864 |
| 360° | 3072 × 1536 | 4096 × 2048 | 1536 × 768 |

On macOS and Linux, Rosmo uses buffered local socket pairs to move full-resolution video frames between FFmpeg and the renderer. These streams stay inside the machine. No listening port is opened. If setup fails, Rosmo falls back to ordinary pipes. Use `ROSMO_PIPES=1 rosmo` to force pipes for comparison.

Rosmo decodes matched, constant-rate, limited-range BT.709 Osmo lenses in parallel during source playback and export. Two bounded readers feed the GPU without joining the images on the CPU. This uses two FFmpeg processes per active source. On systems with limited decoding resources, launch with `ROSMO_SERIAL_LENSES=1 rosmo` to use one process per source. Proxy, single-frame, unmatched and RGB inputs retain their existing decode paths.

Large timeline drags temporarily use a matching LRF. Source playback and detail share a decoder. The sequence monitor retains unchanged readers across volume, soundtrack and trim edits. Each active reader keeps a bounded window for recent frames. Set `ROSMO_REWIND_MB=0` to disable this window or specify a budget up to 1024 MiB. The default is 160 MiB for frame data, separate from decoder and GPU buffers.

### Vertical edits

Use **Frame → TikTok** or **Reels**. Both choose 9:16, balanced 1080 × 1920 H.264 and a tall monitor. The tinted margins approximate common app overlays. Choose Off to hide them. These guides never enter a render. Tall view has a compact scrubber and camera key markers. Switch to **Full timeline** for music, tracking and trim handles. Converting a landscape shot narrows its horizontal field of view to retain a similar vertical span. Use Undo to recover the original framing and export settings.

### Color management

For log footage, load the camera conversion cube first. Select the transfer function of its output, typically Rec.709. Use sRGB only for sRGB-encoded values. New edits default to Rec.709. Projects from 0.4 open in Legacy to retain their previous control response. The managed path applies exposure and white balance in linear light, adds an adjustable highlight shoulder, then returns to Rec.709 for creative adjustments. See the [ICC BT.709 encoding description](https://registry.color.org/rgb-registry/bt709) and [sRGB transfer functions](https://www.w3.org/TR/css-color-4/#color-conversion-code).

Blend Neutral, Alpine, Film or Mono with **Profile amount**. Use separate shadow and highlight warmth, then target red, yellow, green, cyan, blue or magenta with the color mixer. Save as a .rosmolook to keep the profile settings with the grade and optional cube. Managed grading uses a cached 65 × 65 × 65 transform shared by CPU and GPU. The monitor is 8-bit. Use a 16-bit still or 10-bit HEVC for a precision check. The editor targets SDR and does not perform display calibration or HDR mastering.

### Export

Draft, Balanced and Master control encoder speed and compression. For landscape these resolution options are 720p, 1080p, 1440p and 2160p. The header shows progress, throughput and estimated remaining seconds. Original BT.709 limited-range clips with left-sited chroma use 10-bit P010 input. The decoder prefetches into reusable frame slots. On shared-memory GPUs Rosmo can stage a decoded frame while Rust computes optical flow for that frame. A bounded writer queue overlaps rendering with FFmpeg encoding. Single-clip and sequence GPU export pack left-sited Rec.709 NV12 or P010 directly and use two reusable frame slots. Dissolves and dips operate on the packed planes. Wipe edges align to chroma pairs. Repeated source frames outside transitions are rendered once. For an integer frame interval up to 64, FFmpeg selects frames before sending the raw images to Rust. For variable speeds and fractional intervals Rosmo can select the source samples for both lenses before copying them into Rust. The selection covers up to 32,768 timeline frames or 512 runs per seek. Short or nearly dense intervals use the regular decoder. Set `ROSMO_DENSE_DECODE=1` to disable irregular selection for comparison. CPU fallback uses RGB. Set `ROSMO_RGB_OUTPUT=1` to use FFmpeg for the RGB conversion, or `ROSMO_RGB=1` to compare RGB input decoding. Different chroma resampling can produce small pixel differences.

## Edit a clip

1. Choose a project, then select a clip. Keep matching LRF files beside their originals. Tracking, contact sheets and optional proxy playback use a proxy when its dimensions and duration match. If those checks fail, rosmo decodes the original. The filmstrip shows ungraded views of the source.
2. Choose **Frame** and an aspect ratio. Drag the picture to look around while playing or paused. **Optical flow** adjusts for lens disparity at the seam. Switch to **Fixed** to compare, especially near the camera. **Horizon** levels the camera, holds the heading steady during small swings and follows sustained turns. **Smooth** follows a longer gyro path for flowing turns, with some delay and a faster response during spins. It keeps the horizon level at each frame. **Lock** uses the initial heading. Off leaves the camera orientation unchanged. In 360° mode, an active track follows longitude only. Keep Horizon, Smooth or Lock on to hold the horizon level. Choose a flat view to follow both horizontal and vertical movement.
3. Scrub, then press **I** and **O** to set the first and last included frames. Press **K** to anchor a view. With a keyframe present, moving the camera at a different frame adds a key automatically. Pan takes the shorter path across the 180° boundary. The arrows next to Add keyframe jump between keys. Removing all keys keeps the last selected framing. A playing drag previews the camera continuously and commits one edit when released. Drag diamonds in the keyframe lane to retime between neighboring keys. Drag the mint trim handles, zoom with + and − and pan with the small bar below the music lane.
4. In a flat view or 360°, find a frame where the subject is clear. Choose **Track subject** to hold that frame, then drag a rectangle tightly around a distinctive part of the subject, such as a helmet and goggles. Release to analyze in both directions, up to the clip’s in and out points. Press Escape to cancel selection. For a long recording, set I and O first to limit analysis. Leave the clip untrimmed to track the entire recording.
   - Drag either end of the blue tracking lane, or use **Start here** and **End here** at the playhead. This affects only the camera follow. The reset arrow beside these buttons restores the analyzed range.
   - Use **Camera smoothing** to trade quicker response for steadier motion. Drag the picture to adjust composition. **Hide box** hides the preview overlay. The box never appears in the export.
   - Amber segments in the blue lane indicate estimated positions. The box disappears there. Seek to a clear frame within a gap or beyond the track and choose **Reacquire subject** to draw a new box and join the sections. Check both sides of each obstruction for identity changes. A new **Track subject** analysis can replace the current track. Undo restores it.
   - **Frame → Load track** imports a .rosmotrack for the same source filename and frame count. It keeps the current grade, manual keys, trim and format. The track is adapted to the current stabilization setting. Check the correct recording is open before importing.
   - **Remove** reveals the underlying camera animation. **To keys** or K inside the track converts the follow into editable camera keys, replacing keys within that interval. With several sections this converts all paths together.
5. Choose **Color**. Apply the DJI conversion only to matching D-Log M footage, or load a 3D .cube LUT. Adjust LUT strength, exposure, contrast, saturation, temperature, tint, shadows, highlights, blacks, whites, gamma, vibrance and hue. Scroll down for the lower controls. These apply to the whole clip. Double-click a slider to reset it. Compare toggles an ungraded preview. The histogram samples the preview. Export always uses the edited grade. Choose **Presets → Save as…** to write a fresh .rosmolook file with the 12 adjustments, LUT strength and optional embedded cube. **Load** applies it to the current clip and caches the cube locally. Undo restores the previous grade. Only share presets containing LUTs you may redistribute.
6. Open **Audio**. Load a song or a video with an audio stream at the playhead. Drag the purple block to move it. Adjust music start, source trim, duration, fades and volume. Turn off the camera track to replace it, or mix the two with independent levels. Press **M** to hear the monitor mix. Music timing stays relative to the original clip when the in point changes. Keep the music file available for preview and export.
7. Click the camera icon for a 16-bit PNG, or open **Export** and choose the resolution, codec and audio. The video encoder reads the original file. H.264 produces 8-bit 4:2:0 and HEVC produces 10-bit 4:2:0. The mix is embedded as stereo AAC when an active track overlaps the export. Software encoding is the default. Select VideoToolbox on macOS or NVENC on supported NVIDIA Linux systems for hardware encoding. If your FFmpeg or GPU lacks that codec, select Software. Choose 360° in Frame for a 2:1 equirectangular MP4 with spherical video metadata. Larger output sizes can upscale the source. Existing files are never replaced. Keep the window open until rendering completes.

| Shortcut | Action |
| --- | --- |
| Space | Play or pause |
| Left / Right | Step a frame |
| I / O | Set in / out |
| K | Add or remove keyframe |
| M | Toggle preview sound via ffplay, initially muted |
| B | Compare with original color |
| Cmd or Ctrl + Z | Undo, with Shift to redo |

Each folder keeps clip edits in `.rosmo/edits` and external file references in `.rosmo/links.json`. A local clip is identified by relative path. Linked files use absolute paths. Move the hidden directory with the project. When no local cut exists, Rosmo reads the older per-source autosave under `$XDG_DATA_HOME/rosmo/edits` or `~/.local/share/rosmo/edits`. Each project then saves independently. Source files are read-only. LUT paths are local and must exist on the target machine.

**Upgrading from 0.2, 0.3 or 0.4** — Review framing before export. The new Horizon behavior can change which way an existing edit looks. Previous camera keys remain editable. Select a new box to use the adjustable tracker.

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

Set ROSMO_MODEL explicitly for CLI tracking. The guide command takes an array of at least two objects with increasing frame numbers. For example, use `[{"frame":0,"pan":-30,"tilt":2,"height":18,"visible":true},{"frame":60,"pan":-25,"tilt":3,"height":17,"visible":true}]`. Angles and box height are in degrees relative to the leveled initial heading. Guides separated by up to four seconds with both endpoints visible use local AI matching. Longer gaps and hidden sections use interpolated framing. Mark uncertain guides visible=false. The preview command renders at the original-playback dimensions above.

With no override, render uses the edit saved in the source directory or the legacy autosave. Use `agent cut` for a linked clip in another project. The last example overrides the saved trim with seconds from the beginning of the source, ending just before the last timestamp. JSON stores frame indexes with an exclusive end, [pan, tilt, roll, horizontal FOV] in degrees and [exposure, contrast, saturation, warmth, tint, shadows, highlights]. Format indexes 0–3 correspond to landscape, portrait, square and spherical. Level indexes 0–2 correspond to off, horizon and lock. For compatibility, landscape size indexes 0, 1, 3 and 2 select 720p, 1080p, 1440p and 2160p respectively.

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

The additional track_lift and track_lift_repairs tests use specific selections in the original 0055 chairlift shot. Use --skip track_lift with a different recording and --skip weights_match_torch without Snow Match. The audio test uses a temporary tone to check fade and seek timing. The opt-in media test checks cancellation, overwrite refusal, end-of-clip trimming, audio, 10-bit HEVC, spherical metadata and PNG export. The tooling build enables Rune's scripted snapshots. Headless runs suppress edit persistence.

## Layer sound across cuts

In a project sequence, choose **Clip → Detach clip audio** to put camera sound on its own teal layer. The original shot goes silent. Its layer keeps the speed curve, volume and transition fades from the time you detached it. You can now move or replace the picture without moving the sound. To put the two back together, undo the detach, or remove the layer and raise **Clip audio** again.

Open **Audio → Add music** to place a purple layer at the playhead. Drag a block to move it or drag either edge to trim. Short bars along the bottom show the fades. Select a block or use **Layer** to switch between sounds. The timeline shows three at a time. Start and duration step by one output frame. Source in slips the sound under the picture and uses seconds after speed changes. **Split audio at playhead** cuts outside the fades and selects the new right half. Start a sound before the matching shot to hear it coming, or let it run under the following shot.

**Mute layer** affects playback and export. **M** only toggles monitoring. The mix ends with the video. Keep source files available and use Rosmo 0.24 or later when sharing layered timelines.

## Evaluate stabilization and stitching

Use **Smooth** to follow carving turns and **Horizon** to keep more of the original yaw. Smooth looks for steady points around the ends of turns and reduces their influence during quick head movements. The optical flow solver gives the surface at the cut extra weight when different depths meet, and follows local changes in lens brightness where neighboring samples agree. It cannot recover detail hidden from both lenses.

When comparing builds, keep framing, input resolution, grade, stabilization and source frame range fixed. See **Compare stabilization and inspect stitching** in the agent guide for the playback benchmark and overlap measurements. Repeated playback and export reuse calibrated 10-bit sampling positions within a camera rig. The cache holds positions and interpolation weights, never video frames.

## Scope of this build

The reference camera recorded two 3000 × 3000 HEVC streams at 29.97 fps. Other camera models and firmware layouts may differ. The implementation uses factory lens parameters and per-frame attitude. Optical flow matches the two lenses along epipolar lines in the overlap, aggregates costs in both directions around the seam and refines the displacement near the minimum before warping each lens toward the midpoint. A moving seam favors areas where the lenses agree and avoids cutting through high-contrast edges such as branches. A narrow blend helps reduce double edges. A second pass concentrates on a narrow patch at the join to separate thin foreground features from the background and balances local brightness. The renderer tapers both corrections into the surrounding image. On consecutive frames, recorded gyro motion maps the new overlap into the previous one. Only matching regions carry the previous solution forward. Seeking resets this history, so an isolated frame may differ slightly from continuous playback. Watch for residual ghosting, shimmer, exposure differences and distorted close objects. Proxy resolution can affect flow, so check HQ or a short export. Playback can skip preview frames and audio monitoring can lag. VideoToolbox decoding is enabled for the original on macOS. Large exports can require substantial RAM. Multiple music lanes, semantic object detection and HDR mastering are outside this build.

See THIRD_PARTY.md for the field mapping reference, licenses and credits.
