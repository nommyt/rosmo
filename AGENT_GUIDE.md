# Headless editing with rosmo 0.27

Use `rosmo agent schema` for the command list, edit fields, numeric choices and an example patch. Every agent invocation returns a single JSON value on stdout. Diagnostics go to stderr. Check the exit code before consuming a result. A nonzero exit has an error field. The CLI runs without a Rune window, network service or MCP daemon.

## Review a change with limited context

Start with `rosmo agent guide` for the topic index and `rosmo agent guide keyboard-shortcuts` for one chapter. Use `schema` for syntax, `summary PROJECT` or `timeline DIR` for structure and `query` for specific fields. Query takes 1–24 JSON pointers against inspect, with up to 16 KiB of values. A missing field fails. Array indices start at zero.

```sh
rosmo agent query ride.rosmo /edit/level /edit/flow /edit/grade /edit/color/profile
rosmo agent review ride.rosmo ride.png 6
rosmo agent timeline . query /clips/0/speed /clips/0/edit/camera /output
rosmo agent timeline . review joins.png cuts
rosmo agent timeline . verify Timeline-rosmo.mp4 --decode
```

Review creates a fresh PNG and returns compact JSON. Select 1–36 evenly spaced frames or `at=10,20,30`. A clip uses absolute source frames within the trim. A sequence uses output frames. The cuts option samples the ends, both sides of each join and the overlap midpoint. If this exceeds 36 distinct frames, choose explicit ranges with at=. Read samples in ascending order, row by row. Each shot lists its index, source frame, camera in degrees and tracking status. Null means inactive. An estimate warrants visual inspection. Both shots appear during overlaps.

The final three numbers in each sample give mean preview luma and percentages near black and white. Check intentional dips and bright snow visually. This is a monitor preview. Use still or a short export to judge stitching at full resolution and seams to measure overlap.

Use `rosmo agent verify PROJECT RENDER.mp4` or `rosmo agent timeline DIR verify RENDER.mp4` against the saved revision. Check the JSON ok flag and issues even on a successful exit. Verify checks dimensions, frame count, rate, duration, codec, pixel format, color space and expected audio. Add --decode to read the complete streams and report audio levels when present. Matching metadata cannot prove visual identity. Compare sample frames and listen to the mix. For background exports, compare the job revision to the current revision first.

## Inspect and restore history

```sh
rosmo agent history ride.rosmo
rosmo agent diff ride.rosmo
rosmo agent undo ride.rosmo 7
rosmo agent diff ride.rosmo redo
rosmo agent redo ride.rosmo 8
rosmo agent timeline . history
rosmo agent timeline . diff
rosmo agent timeline . undo 12
rosmo agent timeline . redo 13
```

Substitute the current revision for every write. The first history row is the next action. Diff compares the current file with the next undo target, or the next redo target when requested. It returns up to 32 changes using JSON pointers. Large arrays and arrays of different lengths show counts and the first differing index. Follow up with query if truncated. Undo and redo each advance the revision. A new edit after undo clears redo. Each document retains up to 50 snapshots or 256 MiB. An edit patch or timeline batch may include a top-level note of up to 100 characters for its history label. Keep the hidden history folder beside the document. Media stays external.

## Time captions with the CLI

Use the revision and output frame rate from `rosmo agent timeline DIRECTORY show`. This example needs an existing sequence of at least 60 frames with revision 2.

```sh
rosmo agent timeline "$project" edit - <<'JSON'
{"revision":2,"ops":[
  {"op":"caption","cue":{"start":0,"end":60,"text":"Tree line","style":{"look":"title","size":8,"y":20}}},
  {"op":"split_caption","start":0,"frame":30},
  {"op":"caption","from":30,"cue":{"start":32,"end":60,"text":"Look through the turn"}}
]}
JSON
rosmo agent timeline "$project" camera 40
rosmo agent timeline "$project" review frames.png captions
rosmo agent timeline "$project" srt words.srt
```

The single lane uses inclusive start and exclusive end on the output clock. Cues stay at those times across shot edits. A split copies the text and style. Use the old start as `from` to replace or move a cue. Use `{"op":"remove_caption","start":32}` to delete it. Cues must fit and cannot overlap. Each can contain 1–400 characters across up to six nonempty lines.

- `{"op":"caption_style","style":{"look":"outline","size":6,"y":75}}` updates all cues. Choose `box`, `outline`, `yellow`, `title` or `mono`. Size uses 3–12 percent of the shorter dimension and y places the center 5–95 percent down the picture. Defaults are box, 5 and 80.
- `{"op":"import_srt","path":"words.srt","replace":true}` replaces the lane. Omit replace to merge. Optional `style` applies to imported cues. Paths resolve from the working directory. Use UTF-8, at most 4 MB and 10,000 cues. Timestamps round to sequence frames.
- `{"op":"caption_visibility","visible":false}` skips burned-in captions. Panorama output always skips them. The camera response includes the timed cue and effective `captions_visible`. Review samples up to 36 visible cues. The separate SRT command works even when hidden, clips at sequence end, drops styling and refuses to overwrite files.

## Grade a sequence

Use a single batch for one undo step. This example assumes two shots and revision 3. The duplicate inherits the outgoing join. Copy color changes the destination grade, tone, profile and LUT settings without disturbing reframing, tracking or timing.

```sh
rosmo agent timeline . edit - <<'JSON'
{"revision":3,"note":"Match snow and lift","ops":[
  {"op":"copy_color","index":1,"from":0},
  {"op":"grade","index":1,"exposure":0.2,"shadows":8,"contrast":4},
  {"op":"duplicate","index":1}
]}
JSON
rosmo agent timeline . query /clips/1/edit/grade /clips/2/edit/grade
```

Grade accepts exposure from −3 to +3 EV, contrast, saturation, warmth, tint, shadows and highlights from −100 to 100, and LUT strength as strength from 0 to 100. Omitted controls retain their values.

## Work with folder projects

```sh
rosmo agent new "Winter edits"
dir="$HOME/Documents/Rosmo/Winter edits"
rosmo agent folder "$dir" "/path/to/camera.OSV"
rosmo agent recent
rosmo agent folder "$dir"
rosmo agent cut "$dir" "/path/to/camera.OSV" "$dir/review.rosmo"
rosmo agent export "$dir/review.rosmo" "$dir/camera-rosmo.mp4"
```

To start with existing footage, use its directory directly and skip `new`. With no additional paths, `folder` only scans. Each clip has a source path, an edited flag for folder-local edits and a suggested unused output path. Use that returned path for export. Pass one or more extra files to link them. `cut` snapshots the saved GUI edit into a fresh, revisioned document. `init` starts a clean edit. Editing a document leaves the GUI cut alone until you load it. Avoid concurrent changes to a folder’s media links. CLI export still accepts an explicit destination for automation.

## Compare stabilization and inspect stitching

An edit with `{"revision":0,"set":{"level":3,"flow":true}}` selects gyro-smoothed heading and optical flow. The level values are 0 for Off, 1 for Horizon, 2 for Lock and 3 for Smooth. Smooth uses gyro samples from the source beyond the trim, so adjusting a cut preserves the heading at shared frames. The `smooth-pov` preset requires recorded attitude and sets Smooth, a 170° stereographic lens and −47° pitch. Use `pov` for Horizon with the earlier lens. Board analysis uses Smooth POV when the current level is 3. Both presets require a clean camera edit.

```sh
rosmo agent seams ride.rosmo 7912 18
rosmo agent seams ride.rosmo 7912 633 --summary
rosmo agent playback ride.rosmo 7912 121
```

Use `seams PROJECT [START_FRAME] [COUNT]` on a dual-lens recording. The read-only check defaults to the first 18 frames within the trim, or fewer at the end. Choose 1–120 consecutive frames inside the trim. The first frame starts fresh seam history. Each subsequent frame reuses the previous frame where the gyro indicates overlap.

Append `--summary` to omit per-frame rows and check up to 1800 consecutive frames. The mean p95 field averages the individual frame percentiles. Compare identical trims, start frames, sample counts and source files. Use the same version for judging two edits.

The read-only `playback PROJECT [START_FRAME] [COUNT]` command runs the full-source monitor with the saved framing, stabilization, flow and color settings. It times the first frame separately, then reports steady throughput and frame times including decode waits, rendering and readback. The first frame is included in count (2–1800, default up to 121). Audio, display refresh and interactive UI work are excluded. The adapter and parallel_lenses fields identify the selected device and decoder path. Use `ROSMO_SERIAL_LENSES=1` before the command to compare the combined decoder. To compare frame transfer on macOS or Linux, run the same command with `ROSMO_PIPES=1`. This switches both decode and encode to regular pipes and keeps the lens layout unchanged.

The seams report samples 4096 directions on the selected cut in the full-resolution source. The three mean absolute differences compare lens brightness before alignment (`raw_mae`), after geometric correction (`warped_mae`) and after local brightness compensation (`balanced_mae`), scaled by 255. Per-frame `p95` gives the 95th percentile after compensation. The array starts at the requested source frame. Use `worst_frame` for a visual check of the largest mean residual. Uniform areas can score well even with incorrect geometry. Check a moving export for ghosting or flicker. The measurements are internal to Rosmo and do not require a DJI render.

## Change stitching and stabilization per shot

For an OSV timeline shot, use `{"op":"stabilize","index":0,"level":3,"flow":true}`. Supply at least one of `level` (0 Off, 1 Horizon, 2 Lock, 3 Smooth) and `flow` (true for optical flow, false for fixed). Omitted fields keep their values. The clip equivalent is `{"revision":0,"set":{"level":3,"flow":true}}`. Check both fields in `timeline DIR camera OUTPUT_FRAME` or `summary PROJECT FRAME`. Changing the level of a tracked shot needs the original OSV to preserve subject directions. Existing manual keys keep their relative angles.

## Follow a turn with FPV bank

Use `{"revision":0,"set":{"bank":45}}` on a clip or `{"op":"bank","index":0,"strength":45}` in a timeline batch. The amount is 0–100 and defaults to zero. It is independent of manual keys and works with tracking. The camera banks by up to 28° at full strength. The effect uses source time, so changing the shot speed keeps the same framing. Panorama output ignores the effect.

`summary PROJECT FRAME` and `timeline DIR camera OUTPUT_FRAME` return `camera` before banking, `bank` as a percentage and `render_camera` with roll applied. Use `camera` for new keys to avoid doubling the roll. The rendered angles and tracking bounds in review output use the actual projection. The source must be online to evaluate banked cameras. A saved view includes the strength and re-evaluates it on the destination clip.

## Frame a snowboard run

Set `action_lens` to true for Action wide or false for Standard. It applies to 16:9 with positive curvature, including board analysis and saved gyro views. The field of view is the base angle before reshaping. Existing edits default to Standard.

Choose a trim on a forward-mounted dual-lens recording. These example source frames require at least 8545 frames. Use a fresh folder with the source linked. The preset alone works for a fixed tilt. Skip the board command for that workflow.

```sh
dir="$HOME/Documents/Rosmo/Winter edits"
ride="$dir/ride.rosmo"
rosmo agent init "/path/to/camera.OSV" "$ride"
rosmo agent edit "$ride" - <<'JSON'
{"revision":0,"preset":"smooth-pov","set":{"action_lens":true,"start":7912,"end":8545,"size":2,"hevc":true}}
JSON
rosmo agent board "$ride" 1 0.71
rosmo agent summary "$ride" 8000
rosmo agent sheet "$ride" "$dir/review.png" 16
rosmo agent apply-cut "$dir" "$ride"
rosmo agent timeline "$dir" edit - <<JSON
{"revision":0,"ops":[{"op":"add","project":"$ride"},{"op":"output","size":2,"hevc":true}]}
JSON
rosmo agent timeline "$dir" export --background "$dir/job-1"
rosmo agent status "$dir/job-1"
```

`board PROJECT REVISION [TARGET_Y]` applies the POV preset, then writes linear pitch keys into the trim. The target is a fraction of image height from the top, 0.60 through 0.80, default 0.71. This is a local contrast detector for dark boards on snow. It needs no model. Review the result, especially through occlusions. Existing keys or tracking prevent either POV action. Errors leave the document unchanged. The forward angle is relative to the stabilized camera, so the mounting direction matters. Use `set.curvature` from 0 (rectilinear) to 1 (stereographic) for custom lenses. The preset sets 0.92, a 172° field of view and −47° pitch.

`apply-cut DIRECTORY PROJECT` copies a reviewed document into the folder’s clip editor. It requires the source to be present or linked there and refuses to overwrite an existing folder edit. Open the folder after applying. The document, clip editor and timeline each keep a separate snapshot. Add the document directly to the timeline if you only need a sequence export.

## Reuse a gyro view

Save the current angle and optional camera path, then load the angle on a fresh Osmo edit. These example frames require a source trim containing frame 7912 and a second clip with at least 4681 frames.

```sh
rosmo agent save-view ride.rosmo 7912 Snowboard.rosmoview
rosmo agent init second.OSV second.rosmo
rosmo agent load-view second.rosmo 0 Snowboard.rosmoview angle
rosmo agent fix-view second.rosmo 1 4620 60 0 -10 0 172
rosmo agent summary second.rosmo 4620
rosmo agent summary second.rosmo 4680
```

`save-view PROJECT FRAME FILE` writes a new file without changing the project revision. The first argument after the project for `load-view` and `fix-view` is the expected revision. All frame numbers are absolute source frames. `load-view` defaults to `angle`. Choose `path` instead to replay saved camera angles at proportionate positions in a new trim. Use a fresh camera edit. Loading preserves trim, grade, audio and resolution settings. It sets the aspect ratio, curvature and stabilization (Smooth for Smooth views, Horizon otherwise). Each destination uses its own gyro data. A short target trim that would merge two keys is rejected.

`fix-view PROJECT REVISION FRAME RADIUS_FRAMES PAN TILT ROLL FOV` inserts a local correction. Camera angles are in degrees. The example uses a radius of 60 frames and returns to the saved angle at frame 4680. The closest existing key on each side bounds the change if it falls inside the radius. The command protects active tracking and avoids splitting eased moves outside the requested span. Use `edit` with `keyframe` to adjust a key after insertion.

## Build a sequence

Each project directory has one saved sequence. Use `rosmo agent timeline DIR` to read its revision, clip indices, source trims, timeline ranges, joins, audio, output dimensions and duration. A new sequence starts at revision 0. Use `inspect` after DIR for full edit snapshots.

This example assumes a fresh project with two linked or local videos of at least 180 and 240 frames and a music file longer than 12 seconds. Replace the paths with yours.

```sh
dir="$HOME/Documents/Rosmo/Winter edits"
rosmo agent timeline "$dir" edit - <<'JSON'
{
  "revision": 0,
  "ops": [
    {"op":"add","source":"first.OSV","start":0,"end":180},
    {"op":"add","source":"second.OSV","start":60,"end":240},
    {"op":"split","index":0,"frame":90},
    {"op":"move","index":2,"to":1},
    {"op":"trim","index":2,"start":100,"end":172},
    {"op":"transition","index":0,"kind":"dissolve","frames":12},
    {"op":"transition","index":1,"kind":"wipe","frames":8},
    {"op":"speed","index":1,"speed":0.75},
    {"op":"motion","index":1,"easing":1,"blur":2},
    {"op":"volume","index":1,"volume":35},
    {"op":"music","path":"song.wav","start":0,"offset":1,"duration":10,"volume":55,"fade_in":0.4,"fade_out":1},
    {"op":"output","format":1,"size":1,"hevc":false,"hardware":false,"quality":1}
  ]
}
JSON
rosmo agent timeline "$dir" still 84 join.png
rosmo agent timeline "$dir" export --background winter-job
rosmo agent status winter-job
```

- `edit` accepts a JSON file or stdin. Operations run in order on a working copy. An invalid edit or stale revision leaves the saved sequence unchanged. A successful batch advances the revision once. Each index refers to the result of all preceding operations.
- `add` uses a filename relative to the project directory or the absolute source returned by `agent folder`. Provide `project` instead of `source` to use an explicit .rosmo document. Its video must belong to the folder project. Optionally pass an insertion `index` and source trim. Edit settings, keyframes, LUT references and tracking are snapshotted. The first clip chooses the frame rate. Set output after inserting it.
- Source `start` is inclusive and `end` exclusive. A split uses an absolute source frame inside the trim. A move uses the final zero-based destination index. `{"op":"remove","index":1}` removes a segment. Transitions stay at their positions during a move.
- `speed` is an absolute multiplier in [0.25, 8]. It clears any speed curve and changes the output range and camera audio tempo. A split inherits the multiplier. Apply speed before overlaps if the new range is short. Read back the new ranges before placing music. Overlaps remain in output frames and soundtrack timing stays in seconds.
- `motion` accepts either or both of `easing` (0 smooth, 1 linear, 2 ease in, 3 ease out, 4 hold) and `blur` (0 off, 1 90°, 2 180°, 3 360°). The same fields work in `set` on a standalone edit. Easing affects the manual camera keys. Blur follows the virtual camera within the current source image. Hold disables blur. Use `timeline DIR inspect` to check the original keys.
- A transition follows the specified index. Use `cut` with zero frames. Use positive output frames for `dissolve`, `wipe`, `dip`, `dip_white`, `slide_left`, `slide_right`, `iris`, `wipe_right`, `wipe_down`, `split` or `diagonal`. A split transition reveals the center and expands outward. The separate split operation divides a clip. Timeline ranges include overlaps. Leave a non-overlapping frame on every shot.
- Camera transitions also take positive output frames. Use `whip_left`, `whip_right`, `spin_left`, `spin_right`, `zoom_in`, `zoom_out`, `planet` or `tunnel` with a reframed output (formats 0–2). For example, `{"op":"transition","index":0,"kind":"planet","frames":35}` joins shots 0 and 1. The camera move runs on both shots after source effects. Rotation covers 360°. Prefer spherical footage. Flat footage can reveal black borders.
- Use `timeline DIR camera FRAME INDEX` for each side. During a camera move, `transition` reports `kind`, `phase` and `incoming`. Compare `render_camera` and `render_curvature` for the projected result. Keep `camera` for key edits. Use `timeline DIR review joins.png cuts` to see the before, middle and after frames.
- Music times are in seconds. Gain is a percentage from 0 through 200. Legacy `music` replaces layer zero. Omit duration to use the remaining audio. `clear_music` removes the first layer and shifts the others down. `volume` sets camera gain per clip. The output fields follow the single-clip schema. Explicit document, music and destination paths resolve from the current working directory.
- `export [OUTPUT.mp4] [--background NEW_JOB_DIRECTORY]` defaults to a fresh `Timeline-rosmo.mp4` in the project folder. A detached render uses an immutable snapshot and supports the same status and cancel commands as a single-clip job. Use a new job directory on every run.

### Retime a sequence

Send a `speed_ramp` operation with exactly one of `preset` or `points`. The presets are `ramp_up`, `ramp_down`, `highlight`, `rush`, `montage` and `pulse`. For two shots with the second trimmed to source boundaries 300–540, use the current revision and adapt this batch.

```json
{"revision":1,"ops":[
  {"op":"speed_ramp","index":0,"preset":"highlight"},
  {"op":"speed_ramp","index":1,"points":[[300,1],[360,3],[420,0.5],[480,0.5],[540,1]]}
]}
```

Each pair gives an absolute source frame boundary and a multiplier from 0.25 through 8. Use 2–32 strictly increasing boundaries from zero through the exclusive source end. Speed changes linearly in playback time. Between two points the duration in seconds is twice their source frame distance divided by the source fps and the sum of the multipliers. The outer rates extend to uncovered frames. Trim and split keep the original path. A new curve replaces the path on the selected shot.

`timeline DIR show` returns `curve` and a null `speed` for variable timing. For a constant rate it returns an empty curve and a numeric speed. Use `timeline DIR camera OUTPUT_FRAME` for the rate at the displayed source frame. Camera audio uses pitch correction on macOS and Linux. Slow motion repeats existing samples. Check the output ranges before adding transitions and music.

### Edit camera connections

Use the source frame of the **starting** key. The next key ends the move. Set one curve on a clip with `rosmo agent edit ride.rosmo -` and a patch like `{"revision":2,"connection":{"frame":120,"curve":"glide"}}`. For a sequence, pass a batch to `rosmo agent timeline DIR edit -`. Both keys must be in the shot.

```json
{"revision":1,"ops":[
  {"op":"keyframe","index":0,"frame":10,"camera":[170,-47,0,165]},
  {"op":"keyframe","index":0,"frame":50,"camera":[-170,-30,0,135]},
  {"op":"keyframe","index":0,"frame":90,"camera":[170,-47,0,165]},
  {"op":"connection","index":0,"frame":10,"curve":{"custom":[0.55,0,0.85,1]}},
  {"op":"connection","index":0,"frame":50,"curve":"fast_both"}
]}
```

Choose `smooth`, `linear`, `ease_in`, `ease_out`, `hold`, `fast_both`, `glide` or `inherit`. Inherit removes the override. For cubic Bézier controls use `{"custom":[x1,y1,x2,y2]}` with every value in [0,1] and x1 ≤ x2. Time is normalized between the two keys. The curve sets progress for pan, tilt, roll and field of view. Subject tracking can take over individual axes. The shot speed and audio timing stay unchanged.

Read `connection` in `summary PROJECT FRAME` or `timeline DIR camera OUTPUT_FRAME INDEX` for the active source endpoints, effective curve, inheritance flag and progress. The `connections` map contains explicit overrides keyed by source frame. A complete replacement via `set.keys` clears that map. Use `keyframe` for a single adjustment. The `path` option of `load-view` rescales the keys and their curves, while `angle` loads a static view.

### Apply camera effects

Use `rosmo agent timeline DIR camera OUTPUT_FRAME [INDEX]` to find the source frame. Read `clips[].effects` in `timeline DIR show`. Place a timed effect on an existing shot, including one with tracking or manual keys. For a shot containing source frames 120 through 209, using the current revision in place of 1, run

```sh
rosmo agent timeline "$dir" edit - <<'JSON'
{"revision":1,"ops":[
  {"op":"camera_effect","index":0,"effect":{"kind":"tiny_planet","start":120,"end":210,"shape":"pulse","strength":100}}
]}
JSON
```

To move or replace an effect include `"replace":120` in the operation, using the original start. Remove it with `{"op":"camera_effect","index":0,"replace":120,"effect":null}`. For a standalone cut, `agent edit` with `{"revision":1,"set":{"effects":[{"kind":"punch_in","start":120,"end":210,"strength":50}]}}` replaces the full list. An empty list clears the effects.

Use absolute source frames with an exclusive end. Keep effects sorted, at least three frames long and disjoint, up to 256 per recording in each shot. Strength runs from 0 to 100 and defaults to 100. Choose `pulse` (default), `enter`, `exit` or `hold`. Kinds include `tiny_planet`, `sky_tunnel`, `planet_twist`, `tunnel_twist`, `punch_in`, `pull_wide`, `roll_left`, `roll_right`, `whip_left` and `whip_right`. Use 360° footage for globe projections and whips. Panorama output ignores this layer.

Inspect `camera` for the underlying path and `render_camera`, `render_curvature` and `effect` for the rendered framing in `timeline DIR camera` or `agent summary`. Keep the underlying path when changing a key to avoid baking in the bank or effect twice. Review frames before, during and after a speed change or transition.

### Reframe a timeline shot

Use `rosmo agent timeline DIR camera OUTPUT_FRAME [INDEX]` to resolve the playhead into an absolute source `frame`, segment `index`, current `camera`, visible keys, tracking state and timeline revision. At overlaps, specify the segment index or the incoming clip wins. At high speeds a key can land between displayed samples. Use its reported source frame for exact edits.

For a clean 120-frame shot starting at source frame 0, at normal speed with matching frame rates, the following adds an editable push-in, adjusts an intermediate key and moves it. Substitute the actual revision and frame numbers.

```sh
rosmo agent timeline "$dir" camera 45 0
rosmo agent timeline "$dir" edit - <<'JSON'
{"revision":1,"ops":[
  {"op":"camera_move","index":0,"kind":"push_in"},
  {"op":"keyframe","index":0,"frame":45,"camera":[12,-28,0,95]},
  {"op":"move_keyframe","index":0,"frame":45,"to":52}
]}
JSON
rosmo agent timeline "$dir" still 52 preview.png
```

- Camera moves include `push_in`, `pull_out`, `pan_left`, `pan_right`, `tilt_up`, `tilt_down`, `sky_flip_cw`, `sky_flip_ccw`, `roll_cw`, `roll_ccw`, `orbit_cw` and `orbit_ccw`. Use `{"revision":0,"camera_move":"tilt_up"}` in a standalone edit or `{"op":"camera_move","index":0,"kind":"tilt_up"}` in a timeline batch. These create editable keys over the trim and reject existing keys inside it or active tracking. Orbits and flips need at least five source frames and set linear interpolation. Other moves set smooth easing. Easing applies to the whole edit.
- To track directly from an unblended output frame, use `rosmo agent timeline DIR track REVISION INDEX OUTPUT_FRAME LEFT TOP RIGHT BOTTOM [MODEL.rosmoext]`. Bounds are normalized in the output monitor. With zero or one subject the analysis covers the shot trim. With several sections it replaces only the one containing the seed. Use `timeline DIR camera OUTPUT_FRAME INDEX` to check the resulting box. Undo with the new revision to recover a previous track.
- To change a tracked shot without baking, send `{"op":"follow","index":0,"settings":{"mode":"pan","ease_seconds":0.4,"smooth":75}}`. For standalone edits use the same settings in `follow`. Modes are `both`, `pan` or `tilt`. Easing takes 0–5 seconds per end, capped at a third of the active duration. Use absolute source frames for start and exclusive end inside the analyzed track. Read `follow.gaps` in the timeline camera response or `tracking.gaps` in the clip summary for estimated ranges, with exclusive ends.
- `keyframe` inserts or replaces a source frame. Omit `camera` to hold the interpolated view. A camera array contains pan, tilt, roll and horizontal field of view in degrees using the output lens. Add a positive `radius` in source frames for local return keys. On a portrait timeline the snapshot adopts the converted portrait lens on first insertion.
- `move_keyframe` uses absolute source frames for both `frame` and `to`. Crossing another key or leaving the trim fails the batch. `remove_keyframe` requires `index` and an existing source `frame`.
- Camera keys can be edited inside manual gaps. To edit a tracked frame explicitly request `{"op":"bake_track","index":0}` before editing. This replaces tracking with sampled camera keys on that snapshot. Choose a reframed output before editing a 360° panorama.

## Mark highlights with the CLI

Use `agent edit PROJECT -` to send one or more changes in `marks`. Source frames are absolute and zero-based. Use the current revision from `agent summary PROJECT`. For a clip with at least 241 frames try

```json
{"revision":0,"marks":[
  {"frame":60,"color":"mint","label":"Approach"},
  {"frame":210,"color":"mint","label":"Exit"}
]}
```

In a fresh sequence whose project folder already includes the recording, send this to `agent timeline DIR edit -`. The first shot inherits the saved source flags. Without an index, a mark belongs to the timeline and uses an output frame. With an index, the mark belongs to that shot and uses an absolute source frame.

```json
{"revision":0,"ops":[
  {"op":"add","project":"ride.rosmo"},
  {"op":"mark","index":0,"mark":{"frame":60,"to":62}},
  {"op":"highlights","index":0,"before":30,"after":30,"color":"mint"},
  {"op":"mark","mark":{"frame":0,"label":"Downbeat","color":"rose"}}
]}
```

Marker changes use `frame`, optional `label` (one line, 80 characters), and optional `color` (amber, mint, blue, rose or violet). Reusing a frame updates just the supplied fields. Move with `to`. A collision fails the batch. Use `{"frame":62,"remove":true}` to delete one marker. Timeline show includes the absolute cues in `marks`, each clip’s visible source marks and all visible positions in `markers` with output frame, shot index or null, original frame, color and label.

Highlights includes the marked frame, plus `before` and `after` source frames, clipped to the shot. Omit color to include all shot marks. Overlapping or adjacent ranges merge. Review the new indexes before editing downstream shots. Existing independent audio and absolute timeline cues remain fixed. Use `agent review PROJECT marks.png marks` or `agent timeline DIR review marks.png marks` for up to 36 distinct visible times.

## Audit a subject path

Use `agent gaps PROJECT` or `agent timeline DIR gaps` to list contiguous estimated intervals across all active subjects. The `range` is half-open in the returned clock, and `frame` is its center. The `source` interval and `seed` refer to the original footage. The sequence command also returns the shot index and omits gaps skipped by retiming. Indices start at zero.

Generate a contact sheet with `agent review PROJECT gaps.png gaps` or `agent timeline DIR review gaps.png gaps`. It shows up to 36 longest gaps at their displayed midpoints, in time order. Coincident centers share a tile. Check the visible subject and use the repair commands at a clear frame. The list reports estimated samples. It cannot detect every incorrect identity. Rerun it after repair.

## Edit audio layers

Read `rosmo agent timeline DIR show` for the revision, frame rate and zero-based `audio_layers` in mix order. Use `timeline DIR edit -` with the current revision. For a sequence with one audible shot longer than 90 output frames and no existing music, try

```json
{"revision":1,"ops":[
  {"op":"detach_audio","index":0},
  {"op":"split_audio","lane":0,"frame":90},
  {"op":"audio","lane":1,"settings":{"volume":52,"fade_in":0.12}},
  {"op":"add_audio","path":"song.wav","settings":{"start":0,"offset":1,"volume":25}}
]}
```

Detaching appends a layer, mutes the picture and snapshots its original speed, gain and transition fades. Split uses an absolute output frame outside both fades and appends the right half. Each layer stays fixed when the picture changes. Overlapping layers mix through the end of the video. `settings` accepts any subset of `start`, `offset`, `duration`, `fade_in`, `fade_out` (seconds), `volume` (0–200 percent) and `muted` (boolean). Offset uses the retimed source clock. Add without a duration to use the rest of the file. `{"op":"remove_audio","lane":1}` closes the gap in lane numbers. Removing detached audio leaves the camera muted. Use `volume` on the shot to restore it. Check the result with `timeline DIR verify FILE --decode`.

## Switch tracked subjects

Read `subjects` in a clip summary or each clip of `timeline DIR show`. The sorted pairs are inclusive start and exclusive end in source frames. `summary PROJECT FRAME` and `timeline DIR camera OUTPUT_FRAME INDEX` report the nearest path and its `active` flag. Check that flag before assuming the subject controls the camera.

Use `add-track` to analyze an empty interval. The following examples use two boxes from different views of the same shot. Replace the revisions and select your boxes with `scout` first. The seed and both bounds use source frames on a clip.

```sh
rosmo agent add-track run.rosmo 2 4520 4500 4540 .674 .475 .739 .70 --view -103 -15 126
rosmo agent add-track run.rosmo 3 4580 4540 4650 .432 .475 .55 .826 --view -64 -15 126
echo '{"revision":4,"follow":{"at":4580,"handoff":"smooth","ease_seconds":0.4}}' | rosmo agent edit run.rosmo -
rosmo agent summary run.rosmo 4580
```

On a timeline use `rosmo agent timeline DIR add-track REVISION INDEX OUTPUT_FRAME SOURCE_START SOURCE_END LEFT TOP RIGHT BOTTOM [MODEL.rosmoext]`. Only the seed is in output time. A range that overlaps any active path is rejected. Inspect the result because matching can stop early.

- Select a section with `follow.at` using a source frame it covers. Use the same properties under `settings` in a timeline `follow` operation. Set the incoming `handoff` to `smooth`, `linear`, `cut` or `manual`. A gap always uses the manual camera.
- To divide a path at source frame 90 use `{"op":"follow","index":0,"settings":{"split":90}}`. Then `track` with a seed in the second section to replace only that path. Splitting partitions the samples and keeps their settings. Use undo to rejoin.
- To delete one section use `{"op":"follow","index":0,"settings":{"at":90,"remove":true}}`. Split and remove are separate operations from adjustments. A clip patch with `set.tracking` set to null clears every section. A track file import also replaces all sections. For `rosmo track-pack INPUT.OSV EDIT.json SOURCE_FRAME` supply a covered source frame to export a single path from a multi-section edit.

## Repair a tracked shot

Read `agent summary` on a clip or `agent timeline DIR camera OUTPUT_FRAME` on a sequence. Inspect `tracking.gaps` or `follow.gaps`, respectively. Each pair is a half-open interval of source frames. Confirm the same subject is visible before drawing a box. Use `scout` for a temporary search view when the subject has left the crop.

```sh
rosmo agent scout run.rosmo 4630 0 -12 130 scout.png
rosmo agent recover-track run.rosmo 1 4630 .456 .302 .534 .73 Snow.rosmoext --view 0 -12 130

rosmo agent timeline "$dir" scout 0 12 0 -12 130 shot.png
rosmo agent timeline "$dir" pin-track 4 0 12 8 .456 .302 .534 .73 --view 0 -12 130
rosmo agent timeline "$dir" retrack 5 0 12 30 .456 .302 .534 .73 --view 0 -12 130
```

Use your own revision, frames and box. The four normalized coordinates are left, top, right and bottom. Append the same `--view PAN TILT FOV` used for scouting, in degrees. Omit it for a selection from the current output. Scouting is read-only. Timeline commands take a zero-based shot index and an unblended output frame. Clip commands use a source frame. The remaining arguments are shared.

- `pin-track` and `retrack` take a radius in **source frames** before the box, from one frame through 30 seconds. Both respect the cut and active tracking interval. Pin corrects the selected position and tapers the change. Retrack reanalyzes that neighborhood.
- `recover-track` takes the box directly and searches the selected gap or extends the track. `track` replaces a single path as described above. All automatic searches accept a local model after the box.
- To interpolate across an obstruction, send `{"revision":2,"follow":{"bridge":[4628,4640]}}` to clip edit, or include `{"op":"follow","index":0,"settings":{"bridge":[4628,4640]}}` in a timeline edit. Both anchors must be observed **source frames** inside the active track and shot. The endpoints stay fixed. Every frame strictly between them becomes estimated, including any earlier false matches.

Review the result and its boundaries. A blue match can still be the wrong person. Edits preserve manual camera keys, and applying them on a timeline leaves the source project unchanged.

## Make and review a portrait cut

Run from a working directory with a fresh project, output and job name. Use the absolute path to your OSV. The example assumes a recording of at least 90 frames.

```sh
rosmo agent init "/path/to/camera.OSV" run.rosmo
rosmo agent summary run.rosmo
rosmo agent edit run.rosmo - <<'JSON'
{
  "revision": 0,
  "preset": "reels",
  "set": {
    "start": 0,
    "end": 90,
    "grade": [0.1, 4, 2, 0, 0, 6, -8],
    "color": {"input": 1, "profile": 1, "mix": 55, "shoulder": 20}
  },
  "keyframe": {"frame": 0, "camera": [0, -5, 0, 48]}
}
JSON
rosmo agent validate run.rosmo
rosmo agent sheet run.rosmo review.png 12
rosmo agent still run.rosmo 45 detail.png
rosmo agent export run.rosmo reel.mp4 --background reel-job
rosmo agent status reel-job
```

The sheet command samples the trim at evenly spaced bin centers. Use 1–36 tiles. The result gives frame numbers in row-major order, columns, tile dimensions, fps and proxy usage. Use still for a 16-bit PNG from the original lenses. The desktop guides and selection overlay are excluded from these renders. Use inspect for the complete JSON, which may include thousands of tracking samples. Use summary with an optional frame number to get the camera, box, estimated frame count and current revision in a small response.

## Transfer camera keys

For one source, run `rosmo agent keyframes INPUT.rosmo FIRST LAST`. For a sequence, run `rosmo agent timeline DIRECTORY keyframes INDEX FIRST LAST`. Both return the revision and a portable `block`. Use exact source-frame key positions, including both endpoints. Use the same key twice to copy one angle. Index is zero-based. The timeline command uses the shot's current output crop.

This example copies a camera move from shot zero to shot one and fits it to 90 source-frame intervals. Both shots must have enough space inside their trims. Adjust the four frame numbers to the shot timings.

```sh
rosmo agent timeline "$project" keyframes 0 12 72 |
  jq '{revision,ops:[{op:"key_range",index:1,action:{kind:"paste",block:.block,to:150,until:240}}]}' |
  rosmo agent timeline "$project" edit -
```

For single-clip `agent edit`, place the action under `key_range` alongside `revision`. For `timeline edit`, use the action inside a `key_range` operation as above. The following actions use inclusive source frames.

- `{"kind":"move","first":12,"last":72,"to":18,"until":94}` relocates and stretches a group. Omit until to preserve spacing.
- `{"kind":"duplicate","first":12,"last":72,"to":100}` copies locally. An optional until sets the final key.
- `{"kind":"reverse","first":12,"last":72}` mirrors camera timing and curves. Video and audio keep playing forward.
- `{"kind":"delete","first":12,"last":72}` removes the selected keys.
- `paste` takes the block returned by either keyframes command, `to` and optional `until`. Without until, the source frame rates determine the timing. Block keys use relative times from zero. Curves run between adjacent keys. The source default resolves inherited easing when shot defaults differ.

The camera move must fit a free interval inside the trim and outside active subject tracking. Moves cannot cross unrelated keys or tracking. A collision or two keys rounding to one frame rejects the edit. Check the result with `camera` on the output clock or `summary` on the source clock.

## Change an edit

An edit patch may be a JSON path or stdin with a dash. Use the current revision. One successful patch increments it once. A stale change fails, including when another cooperating writer commits during a tracking run. Read the latest project and reconcile before retrying. A sibling .lock file supports advisory locking. Project updates use temporary files and atomic replacement. New projects, still images and MP4 outputs require fresh paths.

Patch operations apply in this order.

1. **preset** chooses pov for a 16:9 wide rider view, tiktok or reels for 1080 × 1920 H.264, landscape for 2560 × 1440, or panorama for 3840 × 1920. Portrait adapts the field of view when switching from landscape. You can override the camera in the same patch.
2. **look** loads a .rosmolook preset, including a cube if present.
3. **set** merges fields of the edit object recursively. Arrays replace entire arrays. Use zero-based frames with an exclusive end. The camera array is pan, tilt, roll and horizontal field of view in degrees. Keys are pairs of frame index and camera. Use set.tracking = null to remove a track. Use set.lut = null to clear the input LUT.
4. **track_file** imports a compatible .rosmotrack. **follow** changes start, end, smooth from 0 to 100 or offset in degrees within the analyzed track. The editor keeps the underlying manual camera.
5. **keyframe** inserts or replaces one camera key. An active follow at that frame must be trimmed or removed first.

Run a box analysis with normalized left, top, right and bottom coordinates on a frame in the trim. This example uses revision 1 and frame 45. Replace the coordinates with a box from your still. Omit the last path to use the conventional matcher.

```sh
rosmo agent track run.rosmo 1 45 0.37 0.29 0.61 0.72 Snow.rosmoext
rosmo agent summary run.rosmo 45
```

The seven grade values are EV, contrast, saturation, temperature, tint, shadows and highlights. Tone controls are blacks, whites, gamma, vibrance and hue. EV ranges from −3 to +3 and hue from −180° to +180°. Other grade and tone sliders range from −100 to +100. Each of six color bands holds hue shift (±60°), saturation and luminance. Keep the complete six-row array when changing one band. Use the schema to see all field names.

## Run exports

Omit --background to wait. For a background export, supply a new directory name. The detached child reads a project snapshot in that directory. The source OSV, LUT and music remain external dependencies. Keep them accessible and unchanged until completion. Poll status until done, failed or canceled. The completed count tracks frames submitted to the encoder. Wait for done before consuming the MP4. Use `rosmo agent cancel reel-job` for cooperative cancellation. See log.txt for FFmpeg diagnostics. A machine shutdown or forced termination can leave stale status. Start a fresh job after checking the output. Jobs do not resume after a restart.

The default encoder is software. Set hardware to true for VideoToolbox on Mac or NVENC on compatible Linux systems. Set hevc to true for 10-bit HEVC. Choose quality 0 for draft, 1 for balanced or 2 for master. MP4 is SDR BT.709. A master export still uses lossy compression.

## Exchange projects with the editor

Open the same OSV in the app and scroll to **Frame → Project file**. **Save copy** creates a new .rosmo project at revision 0. **Load edit** imports the named project's settings into the open clip and participates in undo and autosave. The CLI edits only its explicit project file. A project references absolute local paths. Relink assets when moving it to another system. The older render command expects plain edit JSON. Use agent export for .rosmo projects.
