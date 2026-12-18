# Headless editing with rosmo 0.6

Use `rosmo agent schema` for the command list, edit fields, numeric choices and an example patch. Every agent invocation returns a single JSON value on stdout. Diagnostics go to stderr. Check the exit code before consuming a result. A nonzero exit has an error field. The CLI runs without a Rune window, network service or MCP daemon.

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

## Change an edit

An edit patch may be a JSON path or stdin with a dash. Use the current revision. One successful patch increments it once. A stale change fails, including when another cooperating writer commits during a tracking run. Read the latest project and reconcile before retrying. A sibling .lock file supports advisory locking. Project updates use temporary files and atomic replacement. New projects, still images and MP4 outputs require fresh paths.

Patch operations apply in this order.

1. **preset** chooses tiktok or reels for 1080 × 1920 H.264, landscape for 2560 × 1440, or panorama for 3840 × 1920. Portrait adapts the field of view when switching from landscape. You can override the camera in the same patch.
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
