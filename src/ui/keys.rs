//! One keyframe clipboard for source clips and sequence shots.
use super::*;
use rosmo::{
    edit::{KeyBlock, KeyRange},
    sequence::Change,
};
use rune::{Key, KeyEvent};
use std::ops::RangeInclusive;

#[derive(Clone, Copy)]
struct Selection {
    shot: Option<usize>,
    revision: u64,
    first: usize,
    last: usize,
}
#[derive(Default)]
pub(crate) struct Panel {
    pub open: bool,
    selected: Option<Selection>,
    clipboard: Option<KeyBlock>,
    status: String,
    pub draft: Option<usize>,
}
impl Panel {
    pub fn clear(&mut self) {
        self.selected = None;
        self.draft = None;
        self.status.clear();
    }
}

fn active(s: &State) -> bool {
    s.key_panel.open
        && !s.markers.open
        && if s.studio.active {
            s.studio.tab == 3
                && s.studio.captions.is_none()
                && s.studio.history.is_none()
                && s.studio.doc.output.format != 3
        } else {
            s.tab == 0 && s.edit.format != 3
        }
}

pub(super) fn highlight(s: &State, shot: Option<usize>) -> Option<RangeInclusive<usize>> {
    let selected = s.key_panel.selected?;
    (active(s)
        && selected.shot == shot
        && (shot.is_none() || selected.revision == s.studio.doc.revision))
        .then_some(selected.first..=selected.last)
}

fn select(s: &mut State, target: Scope, first: usize, last: usize) {
    s.key_panel.clear();
    s.key_panel.selected = Some(Selection {
        shot: target.index,
        revision: s.studio.doc.revision,
        first: first.min(last),
        last: first.max(last),
    });
}

fn visible(target: Scope, s: &State) -> &[(usize, [f32; 4])] {
    let keys = &target.edit(s).keys;
    let lo = keys.partition_point(|k| k.0 < target.start);
    let hi = keys.partition_point(|k| k.0 < target.end);
    &keys[lo..hi]
}
fn nearest(target: Scope, s: &State, frame: usize) -> Option<usize> {
    let keys = visible(target, s);
    let i = keys.partition_point(|k| k.0 < frame);
    keys[i.saturating_sub(1)..(i + 1).min(keys.len())]
        .iter()
        .min_by_key(|k| k.0.abs_diff(frame))
        .map(|k| k.0)
}
fn choose(s: &mut State, mode: &str) {
    let Some(target) = Scope::current(s) else {
        return;
    };
    let Some(key) = nearest(target, s, target.frame) else {
        s.key_panel.status = "Add a camera key first".into();
        return;
    };
    let keys = visible(target, s);
    let (a, b) = selection(s, target).unwrap_or((key, key));
    let (first, last) = match mode {
        "all" => (keys[0].0, keys[keys.len() - 1].0),
        "start" => (key, b),
        "end" => (a, key),
        _ => (key, key),
    };
    select(s, target, first, last)
}

fn selection(s: &State, target: Scope) -> Option<(usize, usize)> {
    let selected = highlight(s, target.index)?;
    let (a, b) = selected.into_inner();
    let keys = visible(target, s);
    (keys.binary_search_by_key(&a, |k| k.0).is_ok()
        && keys.binary_search_by_key(&b, |k| k.0).is_ok())
    .then_some((a, b))
}

fn toggle(s: &mut State) {
    if active(s) {
        s.key_panel.open = false;
        return;
    }
    if s.studio.active {
        if s.studio.doc.output.format == 3 || s.studio.doc.clips.is_empty() {
            s.studio.message = "Choose a reframed shot first".into();
            return;
        }
        s.studio.tab = 3;
        s.studio.cancel_selection();
        s.studio.history = None;
    } else {
        if s.edit.format == 3 {
            s.status = "Choose a reframed canvas first".into();
            return;
        }
        s.tab = 0;
        s.armed = false;
        s.selection = None;
    }
    s.fx_open = false;
    s.key_panel.open = true;
    s.key_panel.clear();
    if Scope::current(s).is_some_and(|t| !visible(t, s).is_empty()) {
        choose(s, "single");
    }
}

pub fn shortcut(s: &mut State, k: &KeyEvent) -> bool {
    if s.markers.open || s.studio.active && s.studio.captions.is_some() {
        return false;
    }
    if k.mods.shift
        && !k.mods.cmd
        && !k.mods.ctrl
        && !k.mods.alt
        && !k.mods.logo
        && matches!(&k.key,Key::Text(t) if t.eq_ignore_ascii_case("k"))
    {
        toggle(s);
        return true;
    }
    if !active(s) {
        return false;
    }
    if k.key == Key::Escape {
        s.key_panel.open = false;
        return true;
    }
    if k.is_command('a') {
        choose(s, "all");
        return true;
    }
    for (key, action) in [('c', "copy"), ('x', "cut"), ('v', "paste")] {
        if k.is_command(key) {
            apply(s, action);
            return true;
        }
    }
    if matches!(k.key, Key::Delete | Key::Backspace) {
        apply(s, "delete");
        return true;
    }
    false
}

// Dragging any selected diamond on either main timeline moves the
// whole range. Keep edits off the playback clock until mouse-up.
pub(super) fn drag(s: &mut State, d: &Drag, shot: Option<usize>, key: usize, to: usize) {
    if d.escaped || d.cancelled {
        s.key_panel.draft = None;
        return;
    }
    let Some(mut target) = Scope::current(s) else {
        return;
    };
    if let Some(index) = shot {
        let Some(c) = s.studio.doc.clips.get(index) else {
            return;
        };
        target = Scope {
            index: shot,
            start: c.start,
            end: c.end,
            frame: key,
            fps: c.fps,
        };
    }
    let Some((a, b)) = selection(s, target) else {
        return;
    };
    let edit = target.edit(s);
    let Some(range) = edit
        .vacant(a, target.start..target.end)
        .filter(|r| r.contains(&b))
    else {
        s.key_panel.status = "Select keys outside tracking".into();
        return;
    };
    let lo = edit.keys.partition_point(|k| k.0 < a);
    let hi = edit.keys.partition_point(|k| k.0 <= b);
    let first = if lo == 0 {
        range.start
    } else {
        range.start.max(edit.keys[lo - 1].0 + 1)
    };
    let end = edit.keys.get(hi).map_or(range.end, |k| range.end.min(k.0));
    let start = to.saturating_sub(key - a).clamp(first, end - 1 - (b - a));
    if d.phase == Phase::Move {
        s.key_panel.draft = Some(start);
    } else if d.phase == Phase::Up {
        s.key_panel.draft = None;
        if d.dx.abs() < 3. {
            target.jump(s, key);
        } else if start != a {
            target.frame = start;
            if let Err(e) = run(s, "move", Some(target)) {
                s.key_panel.status = e.to_string();
            } else {
                s.key_panel.status = "Moved selected keys".into();
            }
        }
    }
}

pub(super) fn preview(s: &State, r: &Option<RangeInclusive<usize>>, key: usize) -> usize {
    if let (Some(first), Some(range)) = (s.key_panel.draft, r)
        && range.contains(&key)
    {
        first.saturating_add(key - range.start())
    } else {
        key
    }
}

fn apply(s: &mut State, command: &str) {
    if let Err(e) = run(s, command, None) {
        s.key_panel.status = e.to_string();
    }
}

fn run(s: &mut State, command: &str, target: Option<Scope>) -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    let target = target
        .or_else(|| Scope::current(s))
        .context("Select a shot first")?;
    let to = target.frame;
    let mut copied = None;
    let action = if command == "paste" {
        KeyRange::Paste {
            block: s.key_panel.clipboard.clone().context("Copy keys first")?,
            to,
            until: None,
        }
    } else {
        let (first, last) = selection(s, target).context("Select keys on the strip first")?;
        if matches!(command, "copy" | "cut") {
            let mut block =
                target
                    .edit(s)
                    .copy_keys(target.start..target.end, target.fps, first, last)?;
            if target.index.is_some() && s.studio.doc.output.format == 1 {
                for (f, cam) in &mut block.keys {
                    *cam = target.edit(s).portrait_at(first + *f);
                }
            }
            if command == "copy" {
                s.key_panel.clipboard = Some(block);
                s.key_panel.status = "Copied to the camera clipboard".into();
                return Ok(());
            }
            copied = Some(block);
        }
        match command {
            "cut" | "delete" => KeyRange::Delete { first, last },
            "reverse" => KeyRange::Reverse { first, last },
            "move" => KeyRange::Move {
                first,
                last,
                to,
                until: None,
            },
            "stretch" => KeyRange::Move {
                first,
                last,
                to: first,
                until: Some(to),
            },
            _ => anyhow::bail!("Unknown key operation"),
        }
    };
    let mut edit = target.edit(s).clone();
    if target.index.is_some() {
        s.studio.doc.output.apply(&mut edit);
    }
    let selected = edit.edit_keys(target.start..target.end, target.fps, action.clone())?;
    if let Some(index) = target.index {
        let rev = s.studio.doc.revision;
        s.studio.change(Change::KeyRange { index, action });
        ensure!(
            s.studio.doc.revision != rev,
            "{}",
            if s.studio.message.is_empty() {
                "No change"
            } else {
                &s.studio.message
            }
        );
    } else {
        edit.validate(s.frames())?;
        ensure!(s.edit != edit, "No change");
        s.change(|e| *e = edit);
    }
    if let Some(block) = copied {
        s.key_panel.clipboard = Some(block);
    }
    s.key_panel.clear();
    if let Some((a, b)) = selected {
        select(s, target, a, b);
    }
    s.key_panel.status = match command {
        "cut" => "Cut to the camera clipboard",
        "delete" => "Removed selected keys",
        "move" => "Moved to playhead",
        "stretch" => "Retimed to playhead",
        "reverse" => "Reversed camera move",
        _ => "Pasted at playhead",
    }
    .into();
    Ok(())
}

fn strip(s: &State, t: Scope) -> El {
    let span = (t.end - t.start - 1).max(1);
    let pos =
        |f: usize| 8. + (TRACK - 16.) * (f.saturating_sub(t.start).min(span) as f32 / span as f32);
    let mut bar = el()
        .key("keys-strip")
        .size(TRACK, 52.)
        .fill(c(BG))
        .radius(6.)
        .cursor(Cursor::Pointer)
        .label("Drag across the camera keys to select a range");
    let range = selection(s, t);
    if let Some((a, b)) = range {
        bar = bar.child(
            el().size(pos(b) - pos(a) + 14., 30.)
                .absolute(pos(a) - 7., 11.)
                .radius(5.)
                .fill(c(0x433526)),
        );
    }
    bar = bar.child(el().size(TRACK - 16., 1.).absolute(8., 26.).fill(c(LINE)));
    let mut prev = -20.;
    for &(f, _) in visible(t, s) {
        let x = pos(f);
        let on = range.is_some_and(|(a, b)| (a..=b).contains(&f));
        if x - prev < 5. && !range.is_some_and(|(a, b)| f == a || f == b) {
            continue;
        }
        prev = x;
        let color = if t.edit(s).tracking_at(f) {
            DIM
        } else if on {
            fx::GOLD
        } else {
            MINT
        };
        bar = bar.child(icon(&KEY, 13.).color(c(color)).absolute(x - 6.5, 19.5));
    }
    bar.child(el().size(1., 46.).absolute(pos(t.frame), 3.).fill(c(LIGHT)))
        .on_drag(move |s: &mut State, d: &mut Drag, _| {
            if d.cancelled || d.escaped {
                return;
            }
            let frame = |x: f32| {
                t.start + (((x - 8.) / (TRACK - 16.)).clamp(0., 1.) * span as f32).round() as usize
            };
            if d.phase == Phase::Down {
                d.data_xy = [d.x, 0.];
            }
            let Some(a) = nearest(t, s, frame(d.data_xy[0])) else {
                return;
            };
            let Some(b) = nearest(t, s, frame(d.data_xy[0] + d.dx)) else {
                return;
            };
            select(s, t, a, b);
            if d.phase == Phase::Up && d.dx.abs() < 3. {
                t.jump(s, a);
            }
        })
}

pub(super) fn button() -> El {
    base("key-ranges", "Edit a group of camera keys")
        .w_full()
        .fill(c(FAINT))
        .px(10.)
        .child(icon(&KEY, 14.).color(c(fx::GOLD)))
        .child(label("Keyframe range", 12., 550., LIGHT))
        .child(spacer())
        .child(mono("Shift K", 11., DIM))
        .on_press(toggle)
}

pub(super) fn panel(s: &State) -> El {
    let mut pane = col().gap(10.).child(
        row()
            .center_y()
            .child(heading("Keyframe range"))
            .child(spacer())
            .child(btn("keys-done", "Done", toggle)),
    );
    let Some(t) = Scope::current(s) else {
        return pane;
    };
    let keys = visible(t, s);
    let selected = selection(s, t);
    let summary = if let Some((a, b)) = selected {
        let count = keys.partition_point(|k| k.0 <= b) - keys.partition_point(|k| k.0 < a);
        let start = s.key_panel.draft.unwrap_or(a);
        if count == 1 {
            format!("One key  ·  frame {start}")
        } else {
            format!("{count} keys  ·  {} → {}", start, start + (b - a))
        }
    } else {
        "No keys selected".into()
    };
    let who = t
        .index
        .map_or_else(|| "Clip".into(), |i| format!("Shot {}", i + 1));
    pane = pane
        .child(line())
        .child(
            row()
                .center_y()
                .child(mono(who, 11., MINT))
                .child(spacer())
                .child(mono(format!("Source frame {}", t.frame), 11., DIM)),
        )
        .child(strip(s, t))
        .child(label("Drag across diamonds or click a key", 12., 450., DIM))
        .child(mono(summary, 12., fx::GOLD))
        .child(
            row()
                .gap(5.)
                .child(btn("keys-single", "One", |s| choose(s, "single")))
                .child(btn("keys-all", "All", |s| choose(s, "all")))
                .child(btn("keys-start", "Set first", |s| choose(s, "start")))
                .child(btn("keys-end", "Set last", |s| choose(s, "end"))),
        )
        .child(
            row()
                .gap(5.)
                .child(btn("keys-prev", "Previous", |s| jump(s, false)))
                .child(btn("keys-next", "Next", |s| jump(s, true)))
                .child(btn("keys-add", "Toggle key", |s| {
                    if s.studio.active {
                        s.studio.camera_key(false)
                    } else if !s.edit.tracking_at(s.frame) {
                        s.keyframe()
                    } else {
                        s.key_panel.status = "Choose a frame outside tracking".into();
                        return;
                    }
                    choose(s, "single");
                })),
        )
        .child(line());
    for group in [
        &[
            ("copy", "Copy"),
            ("cut", "Cut"),
            ("reverse", "Reverse"),
            ("delete", "Delete"),
        ][..],
        &[("move", "Move to playhead"), ("stretch", "End at playhead")],
    ] {
        let mut controls = row().gap(5.);
        for &(op, name) in group {
            controls =
                controls.child(btn(&format!("keys-{op}"), name, move |s| apply(s, op)).grow(1.));
        }
        pane = pane.child(controls);
    }
    if let Some((a, b)) = selected
        && a < b
    {
        pane = pane.child(
            base("keys-play", "Play selected camera keys")
                .w_full()
                .fill(c(FAINT))
                .child(icon(&PLAY, 12.).color(c(MINT)))
                .child(label("Play selection", 12., 550., LIGHT))
                .child(mono(format!("{:.2} s", (b - a) as f64 / t.fps), 11., DIM))
                .on_press(move |s: &mut State| {
                    if let Some(i) = t.index {
                        s.studio.preview_move(i, a, b)
                    } else {
                        s.preview_move(a, b)
                    }
                }),
        );
    }
    pane = pane
        .child(label(
            "Drag gold keys on the timeline to move",
            11.,
            450.,
            DIM,
        ))
        .child(line())
        .child(heading("Camera clipboard"));
    if let Some(block) = &s.key_panel.clipboard {
        pane = pane
            .child(mono(
                format!(
                    "{} {}   ·   {:.2} s   ·   {:.2} fps",
                    block.keys.len(),
                    if block.keys.len() == 1 { "key" } else { "keys" },
                    block.span() as f64 / block.fps,
                    block.fps
                ),
                11.,
                DIM,
            ))
            .child(
                base("keys-paste", "Paste camera keys at the playhead")
                    .w_full()
                    .fill(c(MINT))
                    .hover(c(0xa2ffe6))
                    .press(c(0x55c7ac))
                    .child(label("Paste at playhead", 12., 650., INK))
                    .on_press(|s: &mut State| apply(s, "paste")),
            );
    } else {
        pane = pane.child(label("Copy here, then paste in any shot.", 12., 450., DIM));
    }
    pane.child(label(&s.key_panel.status, 12., 500., fx::GOLD))
}

fn jump(s: &mut State, forward: bool) {
    if s.studio.active {
        s.studio.jump_key(forward);
        return;
    }
    let Some(t) = Scope::current(s) else { return };
    let keys = visible(t, s);
    let next = if forward {
        keys.iter().find(|k| k.0 > t.frame)
    } else {
        keys.iter().rev().find(|k| k.0 < t.frame)
    };
    if let Some(&(f, _)) = next {
        t.jump(s, f);
    }
}
