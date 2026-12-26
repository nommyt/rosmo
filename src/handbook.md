# Rosmo handbook

## First edit

Use the search box to find a tool or browse the Editor and Agents chapters. This guide works offline. Close it with Escape to return to the same playhead.

1. Choose Open folder for existing footage or create a project and import files. Keep each OSV beside its matching LRF. The OSV contains the camera originals. The LRF speeds up preview and analysis.
2. Select a recording. In Frame, choose 16:9 for landscape, 9:16 for a phone, 1:1 for square or 360° for a spherical video. Use Smooth POV for a forward-mounted action camera.
3. Press Space to play. Mark the first and last frames you want with I and O. Hold the view on the first frame with K. Move ahead and drag the picture to create another camera angle. Use the wheel for field of view.
4. Adjust Color and Audio. The camera button saves a full-resolution still. In Export, choose the size, quality and codec, then start the render. Preview sound and exported camera audio have separate controls.
5. For several shots, switch to Sequence and drag media onto the timeline. Click the ruler to seek, S to split and the Camera tab to reframe. Check Output and use Export sequence for one movie.

The original files stay in place. Use a fresh output filename in the CLI. Before moving a project to another computer, copy its hidden .rosmo directory, referenced media, LUT files and music.

## Keyboard shortcuts

Use Command on macOS and Ctrl on Linux for Mod. Shortcuts apply to the current workspace. Text inputs keep their editing keys.

**Playback and navigation**

| Key | Action |
| Space | Play or pause |
| Left / Right | Move one frame |
| Shift + Left / Right | Jump one second |
| Home / End | First or last included frame |
| [ / ] | Previous or next camera key |
| Shift + K | Select, copy, move or reverse camera keys |
| Mod + A / C / X / V | Select all, copy, cut or paste in Keyframe range |
| − / + | Zoom the timeline around the playhead |
| 0 | Fit the timeline |
| M | Toggle audio monitoring |
| P | Add a marker at the current frame |
| Shift + P | Open or close Markers |
| Comma / Period | Previous or next marker |
| Mod + 1, 2, 3, 4 | Switch inspector tabs in screen order |
| Mod + E | Show export settings |
| Mod + Z / Mod + Shift + Z | Undo / redo |
| F1 or Mod + / | Open the guide |
| Escape | Close the guide, dismiss a tool or leave Sequence |

**Clip shortcuts**

| Key | Action |
| I / O | Set the first or last included frame |
| K | Add or remove a camera key, or convert an active track to keys |
| T | Select a subject to track |
| B | Compare the original color |
| F | Add a local framing correction |

**Sequence shortcuts**

| Key | Action |
| C | Edit captions, titles and SRT timing |
| S | Split the shot at the playhead |
| K | Add or remove a key in the shot at the playhead |
| F | Add a local correction with return keys |
| Up / Down | Jump to the previous or next shot |
| Mod + D | Duplicate the selected shot |
| Mod + G | Copy color from the previous shot |
| Mod + Shift + H | Show or hide sequence history |
| Delete / Backspace | Remove the selected shot from the timeline |

## Check a cut

Select the outgoing shot in Sequence → Clip. Use a Whip or Spin to turn through 360°, Zoom to change the field of view, or Planet and Tunnel to open up the ground or sky. Set the overlap in frames. Play transition includes a short lead and tail, then returns to the middle. For a panorama, use a standard transition.

Check the first and last frame and each side of a transition. Use [ and ] to check the camera path. Check fast pans, poles, people and tree edges in a short export at full resolution. A proxy can hide stitching issues. Listen for clicks and check that a song is still aligned after changing speed.

If motion looks too sudden, increase the distance between camera keys or choose Smooth easing. For a short correction, use Fix here. An amber tracking lane means Rosmo estimated the position. Reacquire on a clear frame before trusting a long gap.

## Troubleshooting

- Missing video or music. Restore the original file at the saved path. Check that a linked drive is mounted and readable. A snapshot stores settings and references, not the original media.
- Soft playback. Switch from proxy to Source and pause to let Auto 4K refine the clip monitor. On a slow system, use a matching LRF during editing.
- No sound. Turn on monitoring with M and check ffplay. Check camera volume and the music trim separately. Preview mute leaves exported audio unchanged.
- Missing conversion. Open Color and load the camera LUT or an appropriate cube. Confirm that its output matches the selected transfer function.
- Conflicting edits. Reload the sequence or inspect the latest CLI revision before trying again. Use history to see what changed. A failed revision check leaves the newer document in place.
- Export failure. Confirm FFmpeg is installed, the project folder is writable and there is free space. Try software encoding. Keep source media and the LUT accessible throughout the job.
