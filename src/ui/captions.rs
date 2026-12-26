//! One output-clock lane. Selecting or trimming text never changes source cuts.
use super::*;
use rosmo::{
    captions::{Caption, Look, Style},
    sequence::Change,
};

pub(crate) struct Panel {
    from: Option<usize>,
    text: rune::TextEdit,
    start: usize,
    end: usize,
    style: Style,
    page: usize,
    drag: Option<(usize, Handle)>,
    status: String,
}
#[derive(Clone, Copy)]
enum Handle {
    In,
    Move,
    Out,
}
const PAGE: usize = 10;

fn select(s: &mut State, at: usize, seek: bool) {
    let st = &mut s.studio;
    s.markers = Default::default();
    st.history = None;
    st.cancel_selection();
    let doc = &st.doc;
    let i = doc.captions.partition_point(|c| c.end <= at);
    let selected = doc.caption(at);
    let total = doc.total();
    let mut style = st
        .captions
        .as_ref()
        .map_or_else(Style::default, |p| p.style);
    let (start, end, text) = if let Some(c) = selected {
        style = c.style;
        (c.start, c.end, c.text.as_str())
    } else {
        let next = doc.captions.get(i).map_or(total, |c| c.start.min(total));
        (at, next.min(at + (doc.fps * 2.5).round() as usize), "")
    };
    st.captions = Some(Panel {
        from: selected.map(|c| c.start),
        start,
        end,
        style,
        text: rune::TextEdit::new(text),
        page: i / PAGE,
        drag: None,
        status: String::new(),
    });
    if seek && total > 0 {
        st.seek(start.min(total - 1));
    }
}
pub fn toggle(s: &mut State) {
    if s.studio.captions.take().is_none() {
        select(s, s.studio.frame, false);
    }
}
fn message(s: &mut State, text: String) {
    if let Some(p) = &mut s.studio.captions {
        p.status = text;
    } else {
        s.studio.message = text;
    }
}
fn apply(s: &mut State, op: Change) -> bool {
    let rev = s.studio.doc.revision;
    s.studio.change(op);
    if rev == s.studio.doc.revision {
        message(s, s.studio.message.clone());
        return false;
    }
    true
}
fn save(s: &mut State) {
    let Some(p) = &s.studio.captions else { return };
    let start = p.start;
    let cue = Caption {
        start,
        end: p.end,
        text: p.text.text.trim().into(),
        style: p.style,
    };
    if apply(s, Change::Caption { from: p.from, cue }) {
        select(s, start, false);
    }
}
fn remove(s: &mut State) {
    if let Some(start) = s.studio.captions.as_ref().and_then(|p| p.from)
        && apply(s, Change::RemoveCaption { start })
    {
        select(s, s.studio.frame, false);
    }
}
fn navigate(s: &mut State, next: bool) {
    let Some(p) = &s.studio.captions else {
        return;
    };
    let cues = &s.studio.doc.captions;
    let i = if next {
        cues.partition_point(|c| c.start <= p.start)
    } else {
        cues.partition_point(|c| c.start < p.start)
            .saturating_sub(1)
    };
    if let Some(c) = cues.get(i) {
        select(s, c.start, true);
    }
}
pub fn button(s: &State) -> El {
    let open = s.studio.captions.is_some();
    base("cc", "Captions   C")
        .w(34.)
        .fill(c(if open { LINE } else { PANEL }))
        .child(label("CC", 13., 700., if open { MINT } else { LIGHT }))
        .on_press(toggle)
}
pub fn height(s: &State) -> f32 {
    if s.studio.captions.is_some() || !s.studio.doc.captions.is_empty() {
        30.
    } else {
        0.
    }
}
fn drag(s: &mut State, d: &mut Drag) {
    if d.cancelled || d.escaped {
        if let Some(p) = &s.studio.captions
            && p.drag.is_some()
        {
            select(s, p.from.unwrap_or(s.studio.frame), false)
        }
        return;
    }
    let st = &s.studio;
    let span = st.span();
    let total = st.doc.total();
    if total == 0 || span == 0 || d.w <= 0. {
        return;
    }
    let at = |f: usize| (f as f64 - st.left as f64) as f32 * d.w / span as f32;
    if d.phase == Phase::Down {
        let f = (st.left + (d.x / d.w * span as f32).max(0.) as usize).min(total - 1);
        let handle = st.doc.caption(f).map(|c| {
            let edge = ((at(c.end) - at(c.start)) * 0.25).min(16.);
            if d.x - at(c.start) < edge {
                Handle::In
            } else if at(c.end) - d.x < edge {
                Handle::Out
            } else {
                Handle::Move
            }
        });
        select(s, f, false);
        if let Some(handle) = handle {
            let p = s.studio.captions.as_mut().unwrap();
            p.drag = Some((s.studio.left, handle));
        } else {
            s.studio.seek(f);
        }
        return;
    }
    let st = &mut s.studio;
    let Some(p) = &mut st.captions else { return };
    let (Some(from), Some((left, handle))) = (p.from, p.drag) else {
        return;
    };
    let cues = &st.doc.captions;
    let Ok(i) = cues.binary_search_by_key(&from, |c| c.start) else {
        return;
    };
    let cue = &cues[i];
    if d.dx.abs() < 3. {
        if d.phase == Phase::Up {
            select(s, from, true);
        } else {
            (p.start, p.end) = (cue.start, cue.end);
        }
        return;
    }
    let lo = if i == 0 { 0 } else { cues[i - 1].end };
    let hi = cues.get(i + 1).map_or(total, |c| total.min(c.start));
    if from >= hi {
        p.drag = None;
        return;
    }
    let delta = (d.dx / d.w * span as f32).round() as isize;
    let raw = match handle {
        Handle::Out => cue.end,
        _ => cue.start,
    }
    .saturating_add_signed(delta);
    let spans = st.doc.spans();
    let snap = markers::nearest(
        raw,
        std::iter::once(st.frame)
            .chain([lo, hi])
            .chain(spans.iter().flat_map(|span| [span.start, span.end]))
            .chain(st.doc.marks.iter().map(|m| m.frame)),
        d.w,
        span,
    );
    let end = cue.end.min(hi);
    match handle {
        Handle::In => {
            p.start = snap.clamp(lo, end - 1);
            p.end = end;
        }
        Handle::Out => p.end = snap.clamp(from + 1, hi),
        Handle::Move => {
            let len = end - from;
            p.start = snap.clamp(lo, hi - len);
            p.end = p.start + len;
        }
    }
    if d.phase == Phase::Up {
        p.drag = None;
        if (p.start, p.end) != (cue.start, cue.end) {
            save(s);
        }
    } else {
        st.left = left;
    }
}
pub fn ribbon(s: &State, width: f32) -> El {
    if height(s) == 0. {
        return el().h(0.);
    }
    let st = &s.studio;
    let span = st.span().max(1);
    let at = |f: usize| ((f as f64 - st.left as f64) / span as f64) as f32 * width;
    let mut lane = el()
        .key("caption-lane")
        .size(width, 26.)
        .radius(4.)
        .fill(c(BG))
        .cursor(Cursor::Pointer)
        .on_drag(|s: &mut State, d: &mut Drag, _| drag(s, d));
    if st.doc.captions.is_empty() {
        lane = lane
            .child(label("CC     Select a time to add a caption", 11., 550., DIM).absolute(9., 5.));
    }
    for cue in &st.doc.captions {
        let selected = st.captions.as_ref().filter(|p| p.from == Some(cue.start));
        let (a, b) = selected
            .filter(|p| p.drag.is_some())
            .map_or((cue.start, cue.end), |p| (p.start, p.end));
        let x = at(a).max(0.);
        let w = at(b.min(st.doc.total())).min(width) - x;
        if w <= 0. {
            continue;
        }
        let active = selected.is_some() || st.captions.is_none() && (a..b).contains(&st.frame);
        let ink = if active { 0xe2d9ff } else { 0xb3a6df };
        let mut block = el()
            .size((w - 2.).max(1.), 23.)
            .absolute(x, 1.)
            .radius(4.)
            .fill(c(if active { 0x504273 } else { 0x302a45 }))
            .border(1., c(if active { ink } else { 0x514770 }));
        if w > 43. {
            block = block.child(
                label(
                    abbreviated(&cue.text.replace('\n', " "), ((w - 18.) / 8.) as usize),
                    11.,
                    550.,
                    ink,
                )
                .absolute(8., 4.),
            );
        }
        if active && w > 28. {
            for x in [3., w - 8.] {
                block = block.child(el().size(2., 11.).absolute(x, 6.).fill(c(ink)));
            }
        }
        lane = lane.child(block);
    }
    lane = lane.child(
        el().size(1., 26.)
            .absolute(at(st.frame).clamp(0., width), 0.)
            .fill(c(MINT)),
    );
    el().px(20.)
        .h(30.)
        .child(lane.opacity(if !st.doc.captions_visible() { 0.48 } else { 1. }))
}
fn srt_button(save: bool) -> El {
    let name = if save { "Export SRT" } else { "Import SRT" };
    base(if save { "cc-export" } else { "cc-import" }, name)
        .px(10.)
        .fill(c(FAINT))
        .child(label(name, 12., 550., LIGHT))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let doc = s.studio.doc.clone();
            let opts = FileDialogOptions {
                title: name.into(),
                file_name: save.then(|| "Subtitles.srt".into()),
                filters: vec![("SubRip".into(), vec!["srt".into()])],
                ..Default::default()
            };
            if save {
                tx.save_file(opts, move |s: &mut State, result, _| match result {
                    Ok(Some(mut path)) => {
                        path.set_extension("srt");
                        message(
                            s,
                            match doc.write_srt(&path) {
                                Ok(n) => format!("Saved {n} captions"),
                                Err(e) => e.to_string(),
                            },
                        );
                    }
                    Err(e) => message(s, e.to_string()),
                    _ => {}
                });
            } else {
                let style = s
                    .studio
                    .captions
                    .as_ref()
                    .map_or_else(Style::default, |p| p.style);
                tx.open_file(opts, move |s: &mut State, result, _| {
                    if !std::sync::Arc::ptr_eq(&doc, &s.studio.doc) || !s.studio.active {
                        return;
                    }
                    match result {
                        Ok(Some(path)) => {
                            if apply(
                                s,
                                Change::ImportSrt {
                                    path,
                                    replace: false,
                                    style,
                                },
                            ) {
                                select(s, s.studio.frame, false);
                            }
                        }
                        Err(e) => message(s, e.to_string()),
                        _ => {}
                    }
                });
            }
        })
}
pub fn inspector(s: &State, p: &Panel, h: f32) -> El {
    let st = &s.studio;
    let doc = &st.doc;
    let total = doc.total();
    let fps = doc.fps;
    let look = p.style.look;
    let mut panel = col()
        .key("cc-panel")
        .w(RIGHT)
        .h(h - 56.)
        .px(PAD)
        .py(10.)
        .gap(9.)
        .scroll(ScrollSpec::default())
        .child(
            row()
                .w_full()
                .center_y()
                .gap(4.)
                .child(tool("cc-back", "Previous caption", &BACK, |s| {
                    navigate(s, false)
                }))
                .child(btn("cc-at", "At playhead", |s| {
                    select(s, s.studio.frame, false)
                }))
                .child(tool("cc-forward", "Next caption", &NEXT, |s| {
                    navigate(s, true)
                }))
                .child(spacer())
                .child(if doc.output.format == 3 {
                    label("360° · SRT only", 11., 550., DIM)
                } else {
                    btn(
                        "cc-show",
                        if doc.hide_captions { "Show" } else { "Hide" },
                        |s| {
                            apply(
                                s,
                                Change::CaptionVisibility {
                                    visible: s.studio.doc.hide_captions,
                                },
                            );
                        },
                    )
                }),
        )
        .child(
            rune::text_input(&p.text, TextStyle::new(14., 500.))
                .key("cc-text")
                .w_full()
                .h(72.)
                .px(10.)
                .py(8.)
                .radius(7.)
                .fill(c(BG))
                .border(1., c(LINE))
                .placeholder("Type a caption or title", c(DIM))
                .color(c(LIGHT))
                .on_edit(|s: &mut State| &mut s.studio.captions.as_mut().unwrap().text),
        );
    for (first, name) in [(true, "In"), (false, "Out")] {
        let f = if first { p.start } else { p.end };
        panel = panel.child(
            row()
                .w_full()
                .center_y()
                .gap(5.)
                .child(btn(
                    if first { "cc-in" } else { "cc-out" },
                    name,
                    move |s| {
                        let f = s.studio.frame;
                        if let Some(p) = &mut s.studio.captions {
                            if first { p.start = f } else { p.end = f + 1 }
                        }
                    },
                ))
                .child(spacer())
                .child(mono(timestamp(f, fps), 12., LIGHT))
                .child(btn(
                    if first { "cc-in-" } else { "cc-out-" },
                    "−",
                    move |s| {
                        if let Some(p) = &mut s.studio.captions {
                            let v = if first { &mut p.start } else { &mut p.end };
                            *v = v.saturating_sub(1);
                        }
                    },
                ))
                .child(btn(
                    if first { "cc-in+" } else { "cc-out+" },
                    "+",
                    move |s| {
                        if let Some(p) = &mut s.studio.captions {
                            let v = if first { &mut p.start } else { &mut p.end };
                            *v = (*v + 1).min(total);
                        }
                    },
                )),
        );
    }
    panel = panel
        .child(line())
        .child(heading("Appearance"))
        .child(segment(
            "cc-look",
            ["Box", "Edge", "Gold", "Title", "Mono"],
            look as u8,
            |s, n| {
                if let Some(p) = &mut s.studio.captions {
                    p.style.look = [
                        Look::Box,
                        Look::Outline,
                        Look::Yellow,
                        Look::Title,
                        Look::Mono,
                    ][n as usize];
                }
            },
        ))
        .child(sequence::step(
            "Text size",
            format!("{}%", p.style.size),
            |s, d| {
                if let Some(p) = &mut s.studio.captions {
                    p.style.size = (p.style.size as i32 + d).clamp(3, 12) as u8;
                }
            },
        ))
        .child(sequence::step(
            "Vertical",
            format!("{}%", p.style.y),
            |s, d| {
                if let Some(p) = &mut s.studio.captions {
                    p.style.y = (p.style.y as i32 + 5 * d).clamp(5, 95) as u8;
                }
            },
        ))
        .child(
            row()
                .w_full()
                .gap(6.)
                .child(
                    base("cc-save", "Save caption")
                        .px(14.)
                        .fill(c(MINT))
                        .child(label(
                            if p.from.is_some() {
                                "Save caption"
                            } else {
                                "Add caption"
                            },
                            12.,
                            650.,
                            INK,
                        ))
                        .on_press(save),
                )
                .child(btn("cc-all", "Style all", |s| {
                    if let Some(p) = &s.studio.captions
                        && apply(s, Change::CaptionStyle { style: p.style })
                    {
                        message(s, "Styled all captions".into());
                    }
                })),
        );
    if !p.status.is_empty() {
        panel = panel.child(label(&p.status, 12., 550., 0xffbc73));
    }
    if let Some(from) = p.from {
        panel = panel.child(
            row()
                .gap(6.)
                .child(btn("cc-delete", "Remove", remove))
                .child(btn("cc-split", "Split here", move |s| {
                    if apply(
                        s,
                        Change::SplitCaption {
                            start: from,
                            frame: s.studio.frame,
                        },
                    ) {
                        select(s, s.studio.frame, false);
                    }
                })),
        );
    }
    panel = panel.child(line()).child(
        row()
            .gap(8.)
            .child(srt_button(false))
            .child(srt_button(true)),
    );
    let page = p.page.min(doc.captions.len().saturating_sub(1) / PAGE);
    panel = panel.child(
        row()
            .w_full()
            .center_y()
            .child(heading(&format!("Captions   ·   {}", doc.captions.len())))
            .child(spacer())
            .child(tool("cc-prev-page", "Previous page", &BACK, move |s| {
                if let Some(p) = &mut s.studio.captions {
                    p.page = page.saturating_sub(1);
                }
            }))
            .child(tool("cc-next-page", "Next page", &NEXT, move |s| {
                if let Some(p) = &mut s.studio.captions {
                    p.page = page + 1;
                }
            })),
    );
    for cue in doc.captions.iter().skip(page * PAGE).take(PAGE) {
        let start = cue.start;
        panel = panel.child(
            base(&format!("cc-row-{start}"), "Select caption")
                .w_full()
                .h(39.)
                .px(8.)
                .fill(c(if p.from == Some(start) { LINE } else { FAINT }))
                .child(mono(
                    timestamp(start, fps),
                    10.,
                    if start < total { MINT } else { DIM },
                ))
                .child(label(
                    abbreviated(&cue.text.replace('\n', " "), 19),
                    12.,
                    500.,
                    LIGHT,
                ))
                .child(spacer())
                .on_press(move |s: &mut State| select(s, start, true)),
        );
    }
    col()
        .size(RIGHT, h)
        .fill(c(PANEL))
        .child(
            row()
                .h(55.)
                .px(PAD)
                .center_y()
                .w_full()
                .child(label("Captions", 15., 650., LIGHT))
                .child(spacer())
                .child(btn("cc-close", "Done", toggle)),
        )
        .child(line())
        .child(panel)
}
