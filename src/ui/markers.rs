//! A marker lives on one clock, even when multiple shots overlap.
use super::*;
pub(super) mod queue;
use rosmo::{
    markers::{Color as Hue, Mark, Position},
    sequence::Change,
};

type Target = (Option<usize>, usize);

pub(crate) struct Panel {
    pub open: bool,
    pub(crate) review: Option<queue::Queue>,
    shot: bool,
    selected: Option<Target>,
    label: rune::TextEdit,
    hue: Hue,
    drag: Option<(Target, usize)>,
    error: String,
    handles: [u32; 2],
    filter: bool,
}
impl Default for Panel {
    fn default() -> Self {
        Self {
            open: false,
            review: None,
            shot: false,
            selected: None,
            label: rune::TextEdit::new(""),
            hue: Hue::Amber,
            drag: None,
            error: String::new(),
            handles: [3, 4],
            filter: false,
        }
    }
}

const PALETTE: [(Hue, u32, &str); 5] = [
    (Hue::Amber, 0xffbd6a, "Amber"),
    (Hue::Mint, MINT, "Mint"),
    (Hue::Blue, BLUE, "Blue"),
    (Hue::Rose, 0xff8f9e, "Rose"),
    (Hue::Violet, 0xc3a1ff, "Violet"),
];
fn tint(h: Hue) -> u32 {
    PALETTE[h as usize].1
}
fn head(s: &State) -> usize {
    if s.studio.active {
        s.studio.frame
    } else {
        s.frame
    }
}
fn fps(s: &State) -> f64 {
    if s.studio.active {
        s.studio.doc.fps
    } else {
        s.fps() as f64
    }
}
fn view(s: &State) -> (usize, usize, usize) {
    let st = &s.studio;
    if st.active {
        (st.left, st.span(), st.doc.total())
    } else {
        (s.left, s.span(), s.frames())
    }
}
fn points(s: &State) -> Vec<Position<'_>> {
    if s.studio.active {
        s.studio.doc.markers()
    } else {
        s.edit
            .marks
            .iter()
            .map(|marker| Position {
                output: marker.frame,
                index: None,
                marker,
            })
            .collect()
    }
}
fn id(p: Position<'_>) -> Target {
    (p.index, p.marker.frame)
}
fn select(s: &mut State, target: Target, seek: bool) {
    let Some(p) = points(s).into_iter().find(|p| id(*p) == target) else {
        return;
    };
    let (frame, hue, name) = (p.output, p.marker.color, p.marker.label.clone());
    let panel = &mut s.markers;
    panel.review = None;
    panel.selected = Some(target);
    panel.label = rune::TextEdit::new(&name);
    panel.hue = hue;
    panel.shot = target.0.is_some();
    panel.error.clear();
    if seek {
        if s.studio.active {
            let st = &mut s.studio;
            if let Some(i) = target
                .0
                .or_else(|| st.doc.locate(frame, st.index).map(|p| p.0))
            {
                st.index = i;
            }
            st.seek(frame);
        } else {
            s.seek(frame);
        }
    }
}

pub fn toggle(s: &mut State) {
    s.studio.captions = None;
    s.markers.review = None;
    s.markers.open = !s.markers.open;
    if s.markers.open {
        s.studio.history = None;
        if let Some(p) = points(s).into_iter().find(|p| p.output == head(s)) {
            select(s, id(p), false)
        }
    }
}

fn edit(s: &mut State, index: Option<usize>, mark: Mark) {
    let target = (index, mark.to.unwrap_or(mark.frame));
    let removed = mark.remove;
    let mut error = String::new();
    if s.studio.active {
        let st = &mut s.studio;
        let rev = st.doc.revision;
        st.change(Change::Mark { index, mark });
        if rev == st.doc.revision {
            error = st.message.clone();
        }
    } else {
        let mut marks = s.edit.marks.clone();
        match mark.apply(&mut marks, 0..s.frames()) {
            Err(e) => error = e.to_string(),
            Ok(()) => s.change(|e| e.marks = marks),
        }
    }
    s.markers.error = error;
    if !s.markers.error.is_empty() {
        return;
    }
    if removed {
        s.markers.selected = None;
    } else {
        select(s, target, false);
    }
}

pub fn add(s: &mut State) {
    s.studio.captions = None;
    s.markers.review = None;
    let st = &s.studio;
    if st.active && st.doc.clips.is_empty() {
        s.markers.error = "Add a clip first".into();
        return;
    }
    let frame = head(s);
    let target = if st.active && s.markers.shot {
        let Some((i, f)) = st.doc.locate(frame, st.index) else {
            return;
        };
        (Some(i), f)
    } else {
        (None, frame)
    };
    if points(s).iter().any(|p| id(*p) == target) {
        select(s, target, false);
        s.markers.open = true;
        return;
    }
    edit(
        s,
        target.0,
        Mark {
            frame: target.1,
            color: Some(s.markers.hue),
            ..Default::default()
        },
    );
}

pub fn jump(s: &mut State, next: bool) {
    let all = points(s);
    let p = if next {
        all.iter().find(|m| m.output > head(s))
    } else {
        all.iter().rev().find(|m| m.output < head(s))
    };
    if let Some(p) = p {
        select(s, id(*p), true);
    }
}

pub fn button(s: &State) -> El {
    base("markers", "Markers   Shift P")
        .w(30.)
        .fill(c(if s.markers.open { LINE } else { PANEL }))
        .child(icon(&FLAG, 17.).color(c(if s.markers.open { MINT } else { LIGHT })))
        .on_press(toggle)
}

pub fn height(s: &State) -> f32 {
    let has = if s.studio.active {
        !s.studio.doc.marks.is_empty()
            || s.studio
                .doc
                .clips
                .iter()
                .any(|c| !c.visible_marks().is_empty())
    } else {
        !s.edit.marks.is_empty()
    };
    if has { 25. } else { 0. }
}

pub fn snap(s: &State, frame: usize, width: f32) -> usize {
    let (_, span, _) = view(s);
    nearest(frame, points(s).iter().map(|p| p.output), width, span)
}

pub(super) fn nearest(
    frame: usize,
    candidates: impl Iterator<Item = usize>,
    width: f32,
    span: usize,
) -> usize {
    candidates
        .min_by_key(|&f| f.abs_diff(frame))
        .filter(|&f| f.abs_diff(frame) as f32 * width <= 7. * span as f32)
        .unwrap_or(frame)
}

fn drag(s: &mut State, d: &mut Drag) {
    if d.cancelled || d.escaped {
        s.markers.drag = None;
        return;
    }
    let (left, span, total) = view(s);
    if total == 0 {
        return;
    }
    let all = points(s);
    let at = |f: usize| (f as f32 - left as f32) * d.w / span as f32;
    if d.phase == Phase::Down {
        let Some(p) = all
            .iter()
            .filter(|p| (left..left + span).contains(&p.output))
            .min_by_key(|p| ((at(p.output) - d.x).abs() * 100.) as usize)
            .filter(|p| (at(p.output) - d.x).abs() <= 12.)
        else {
            return;
        };
        s.markers.drag = Some((id(*p), p.output));
        if s.studio.active {
            s.studio.stop()
        } else {
            s.pause()
        }
        return;
    }
    let Some((target, _)) = s.markers.drag else {
        return;
    };
    let Some(p) = all.iter().find(|p| id(**p) == target) else {
        s.markers.drag = None;
        return;
    };
    let mut output = (p.output as f64 + (d.dx / d.w) as f64 * span as f64)
        .round()
        .max(0.) as usize;
    let st = &s.studio;
    let spans = st.doc.spans();
    let cuts = spans.iter().flat_map(|r| [r.start, r.end]);
    let landmarks = std::iter::once(head(s))
        .chain(cuts.filter(|_| st.active))
        .chain(all.iter().filter(|m| id(**m) != target).map(|m| m.output));
    output = nearest(output, landmarks, d.w, span).min(total - 1);
    let to = if let Some(i) = target.0 {
        output = output.clamp(spans[i].start, spans[i].end - 1);
        st.doc.clips[i].source_frame(output - spans[i].start, st.doc.fps)
    } else {
        output
    };
    if d.phase == Phase::Move {
        s.markers.drag = Some((target, output));
        return;
    }
    let old = p.output;
    s.markers.drag = None;
    s.markers.open = true;
    if d.dx.abs() >= 3. && output != old && to != target.1 {
        edit(
            s,
            target.0,
            Mark {
                frame: target.1,
                to: Some(to),
                ..Default::default()
            },
        );
        if s.markers.error.is_empty() {
            select(s, (target.0, to), true);
        }
    } else {
        select(s, target, true);
    }
}

pub fn ribbon(s: &State, width: f32) -> El {
    if height(s) == 0. {
        return el().h(0.);
    }
    let (left, span, _) = view(s);
    let at = |f: usize| (f as f32 - left as f32) * width / span as f32;
    let visible: Vec<_> = points(s)
        .into_iter()
        .filter(|p| (left..left + span).contains(&p.output))
        .collect();
    let mut bar = el()
        .key("marker-lane")
        .size(width, 22.)
        .radius(4.)
        .fill(c(BG))
        .cursor(Cursor::Pointer)
        .on_drag(|s: &mut State, d: &mut Drag, _| drag(s, d));
    for (i, p) in visible.iter().enumerate() {
        let x = at(p.output);
        let hue = tint(p.marker.color);
        let active = s.markers.selected == Some(id(*p));
        let right = visible.get(i + 1).map_or(width, |p| at(p.output));
        let y = if p.index.is_some() { 10. } else { 2. };
        bar = bar
            .child(
                el().size(2., 18.)
                    .absolute(x.min(width - 2.), 2.)
                    .fill(c(hue)),
            )
            .child(
                el().size(11., 10.)
                    .absolute(x.min(width - 11.), y)
                    .radius(2.)
                    .fill(c(hue))
                    .border(1., c(if active { LIGHT } else { hue })),
            );
        if right - x > 48. {
            let name = if p.marker.label.is_empty() {
                format!("#{}", i + 1)
            } else {
                p.marker.label.clone()
            };
            bar = bar.child(
                label(
                    abbreviated(&name, ((right - x - 18.) / 7.).min(28.) as usize),
                    11.,
                    550.,
                    hue,
                )
                .absolute(x + 15., 4.),
            );
        }
    }
    if let Some((_, f)) = s.markers.drag {
        let x = at(f).clamp(0., width);
        bar = bar
            .child(el().size(2., 22.).absolute(x, 0.).fill(c(LIGHT)))
            .child(
                mono(timestamp(f, fps(s)), 12., LIGHT)
                    .absolute((x + 4.).min(width - 96.), 3.)
                    .fill(c(BG)),
            );
    }
    el().px(20.).h(25.).child(bar)
}

pub fn inspector(s: &State, h: f32) -> El {
    if let Some(q) = &s.markers.review
        && (!s.studio.active || q.revision == s.studio.doc.revision)
    {
        return queue::inspector(s, q, h);
    }

    let p = &s.markers;
    let st = &s.studio;
    let all = points(s);
    let selected = all.iter().find(|m| Some(id(**m)) == p.selected);
    let mut panel = col()
        .key("marker-panel")
        .w(RIGHT)
        .h(h - 57.)
        .px(PAD)
        .py(12.)
        .gap(10.)
        .scroll(ScrollSpec::default());
    if (st.active && st.doc.clips.iter().any(|c| c.edit.tracking.is_some()))
        || (!st.active && s.edit.tracking.is_some())
    {
        panel = panel.child(btn("marker-gaps", "Review tracking gaps", queue::open));
    }
    if st.active {
        panel = panel.child(segment(
            "marker-clock",
            ["Timeline", "Shot"],
            p.shot as u8,
            |s, i| s.markers.shot = i == 1,
        ));
    }
    let scope = if !st.active {
        "clip"
    } else if p.shot {
        "shot"
    } else {
        "timeline"
    };
    panel = panel.child(
        row()
            .w_full()
            .gap(6.)
            .center_y()
            .child(btn("marker-prev", "‹", |s| jump(s, false)))
            .child(
                base("marker-add", "Add marker")
                    .grow(1.)
                    .fill(c(MINT))
                    .child(label(format!("+   Mark {scope}    P"), 12., 650., INK))
                    .on_press(add),
            )
            .child(btn("marker-next", "›", |s| jump(s, true))),
    );
    if !p.error.is_empty() {
        panel = panel.child(label(&p.error, 12., 550., 0xff9e8b));
    }
    if let Some(m) = selected {
        let (index, frame) = id(*m);
        let source = index.map_or_else(
            || {
                if st.active {
                    "Timeline".into()
                } else {
                    "Clip".into()
                }
            },
            |i| format!("Shot {:02}", i + 1),
        );
        panel = panel
            .child(
                row()
                    .w_full()
                    .center_y()
                    .child(heading(&source))
                    .child(spacer())
                    .child(mono(timestamp(m.output, fps(s)), 12., tint(m.marker.color))),
            )
            .child(
                rune::text_input(&p.label, TextStyle::new(13., 500.))
                    .single_line()
                    .key("marker-name")
                    .w_full()
                    .h(34.)
                    .px(10.)
                    .align_y(rune::Align::Center)
                    .radius(6.)
                    .fill(c(BG))
                    .border(1., c(LINE))
                    .placeholder("Name this moment", c(DIM))
                    .color(c(LIGHT))
                    .on_edit(|s: &mut State| &mut s.markers.label),
            );
        let mut swatches = row().gap(6.);
        for (i, (hue, color, name)) in PALETTE.into_iter().enumerate() {
            swatches = swatches.child(
                base(&format!("marker-color-{i}"), name)
                    .size(46., 30.)
                    .fill(c(FAINT))
                    .border(1., c(if hue == p.hue { color } else { FAINT }))
                    .child(el().size(20., 12.).radius(4.).fill(c(color)))
                    .on_press(move |s: &mut State| s.markers.hue = hue),
            );
        }
        panel = panel.child(swatches).child(
            row()
                .w_full()
                .gap(8.)
                .child(btn("marker-save", "Save marker", move |s| {
                    edit(
                        s,
                        index,
                        Mark {
                            frame,
                            label: Some(s.markers.label.text.trim().into()),
                            color: Some(s.markers.hue),
                            ..Default::default()
                        },
                    )
                }))
                .child(btn("marker-remove", "Remove", move |s| {
                    edit(
                        s,
                        index,
                        Mark {
                            frame,
                            remove: true,
                            ..Default::default()
                        },
                    )
                })),
        );
    } else {
        panel = panel.child(label(
            "Press P while playing to flag a moment.",
            12.,
            450.,
            DIM,
        ));
    }
    if st.active
        && let Some((i, _)) = st.doc.locate(st.frame, st.index)
    {
        let clip = &st.doc.clips[i];
        if !clip.visible_marks().is_empty() {
            let [before, after] = p
                .handles
                .map(|v| (v as f64 * 0.5 * clip.fps).round() as usize);
            let color = p.filter.then_some(p.hue);
            let ranges = clip.highlights(before, after, color);
            let seconds = ranges
                .iter()
                .map(|r| {
                    let mut cut = clip.clone();
                    cut.start = r.start;
                    cut.end = r.end;
                    cut.len_at(st.doc.fps)
                })
                .sum::<usize>() as f64
                / st.doc.fps;
            panel = panel
                .child(line())
                .child(heading(&format!("Highlights   ·   Shot {:02}", i + 1)))
                .child(segment(
                    "marker-filter",
                    ["All shot marks", PALETTE[p.hue as usize].2],
                    p.filter as u8,
                    |s, n| s.markers.filter = n == 1,
                ));
            for (k, title) in ["Before", "After"].into_iter().enumerate() {
                panel = panel.child(sequence::step(
                    title,
                    format!("{:.1} s", p.handles[k] as f32 * 0.5),
                    move |s, d| {
                        let v = &mut s.markers.handles[k];
                        *v = v.saturating_add_signed(d).min(120);
                    },
                ));
            }
            panel = panel.child(label(
                "Replaces this shot. Audio layers stay put.",
                11.,
                450.,
                DIM,
            ));
            if !ranges.is_empty() {
                panel = panel.child(btn(
                    "marker-highlights",
                    &format!(
                        "Keep {} {}   ·   {:.2} s",
                        ranges.len(),
                        if ranges.len() == 1 { "cut" } else { "cuts" },
                        seconds
                    ),
                    move |s| {
                        let rev = s.studio.doc.revision;
                        s.studio.change(Change::Highlights {
                            index: i,
                            before,
                            after,
                            color,
                        });
                        if rev == s.studio.doc.revision {
                            s.markers.error = s.studio.message.clone();
                        } else {
                            s.markers = Default::default();
                        }
                    },
                ));
            } else {
                panel = panel.child(label("No matching shot markers", 12., 500., DIM));
            }
        } else {
            panel = panel.child(label("Add shot markers to cut highlights.", 12., 450., DIM));
        }
    }
    panel = panel
        .child(line())
        .child(heading(&format!("Markers   ·   {}", all.len())));
    // Keep a long logging session from creating thousands of UI nodes.
    let current = all
        .iter()
        .position(|m| Some(id(*m)) == p.selected)
        .unwrap_or_default();
    const PER_PAGE: usize = 12;
    let page = current / PER_PAGE;
    let pages = all.len().div_ceil(PER_PAGE);
    if pages > 1 {
        panel = panel.child(sequence::step(
            "Page",
            format!("{} / {pages}", page + 1),
            move |s, d| {
                let i = page.saturating_add_signed(d as isize).min(pages - 1) * PER_PAGE;
                if let Some(p) = points(s).get(i) {
                    select(s, id(*p), true);
                }
            },
        ));
    }
    for (n, m) in all.iter().enumerate().skip(page * PER_PAGE).take(PER_PAGE) {
        let target = id(*m);
        let scope = if let Some(i) = m.index {
            format!("Shot {:02}", i + 1)
        } else if st.active {
            "Timeline".into()
        } else {
            "Clip".into()
        };
        let name = if m.marker.label.is_empty() {
            format!("Marker {}", n + 1)
        } else {
            abbreviated(&m.marker.label, 26)
        };
        let active = Some(target) == p.selected;
        panel = panel.child(
            base(&format!("marker-row-{n}"), &name)
                .size(TRACK, 48.)
                .px(10.)
                .gap(10.)
                .fill(c(if active { LINE } else { FAINT }))
                .child(el().size(4., 29.).radius(2.).fill(c(tint(m.marker.color))))
                .child(
                    col()
                        .gap(3.)
                        .grow(1.)
                        .child(label(name, 12., 600., LIGHT))
                        .child(mono(
                            format!("{}    {scope}", timestamp(m.output, fps(s))),
                            11.,
                            DIM,
                        )),
                )
                .on_press(move |s: &mut State| select(s, target, true)),
        );
    }
    col()
        .size(RIGHT, h)
        .fill(c(PANEL))
        .child(
            row()
                .h(56.)
                .w_full()
                .px(PAD)
                .center_y()
                .gap(8.)
                .child(icon(&FLAG, 17.).color(c(MINT)))
                .child(label("Markers", 14., 650., LIGHT))
                .child(spacer())
                .child(btn("marker-close", "Done", toggle)),
        )
        .child(line())
        .child(panel)
}
