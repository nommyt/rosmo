use super::*;
use rosmo::sequence::{Change, Kind};
pub const HEIGHT: f32 = 246.;
fn short(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    if stem.starts_with("CAM_")
        && let Some(n) = stem.split('_').nth(2)
    {
        return format!("CAM {n}");
    }
    abbreviated(&stem, 18)
}
pub fn library_drag(s: &mut State, d: &mut Drag, i: usize, w: f32, h: f32) {
    if d.cancelled || d.escaped {
        s.studio.ghost = None;
        return;
    }
    let [x, y] = d.window;
    let moved = d.dx.abs() + d.dy.abs() > 5.;
    let drop = moved && y >= h - HEIGHT && y <= h && x >= 0. && x <= w;
    if d.phase == Phase::Up {
        s.studio.ghost = None;
        if drop {
            let st = &s.studio;
            let f = st.left + (((x - 20.) / (w - 40.)).clamp(0., 1.) * st.span() as f32) as usize;
            let index = if st.active {
                st.doc
                    .spans()
                    .partition_point(|p| (p.start + p.end) / 2 <= f)
            } else {
                usize::MAX
            };
            s.add_part(i, index);
        } else if !moved {
            if s.studio.active {
                s.add_part(i, usize::MAX)
            } else {
                s.select(i)
            }
        }
    } else if moved {
        s.studio.ghost = Some((
            x,
            if drop {
                "Insert clip".into()
            } else {
                "Drop on timeline".into()
            },
        ));
    }
}
pub fn monitor(s: &State, w: f32, h: f32) -> El {
    let st = &s.studio;
    let t = &st.doc;
    let (a, b) = t.output.edit().monitor(false, false);
    let scale = ((w - 30.) / a as f32).min((h - 86.) / b as f32);
    let view = if t.clips.is_empty() {
        col()
            .center()
            .gap(15.)
            .child(icon(&ADD, 34.).color(c(MINT)))
            .child(heading("Build a sequence"))
            .child(label(
                "Drag a video to the timeline or click a clip to add it.",
                13.,
                450.,
                DIM,
            ))
    } else if st.ready {
        el().key("sequence-view")
            .size(a as f32 * scale, b as f32 * scale)
            .pixels_fit(&st.pixels, SurfaceFit::Fit)
            .cursor(Cursor::Pointer)
            .on_press(|s: &mut State| s.studio.toggle())
    } else {
        label("Preparing sequence…", 14., 500., DIM)
    };
    col()
        .size(w, h)
        .fill(c(BG))
        .child(
            row()
                .w_full()
                .h(42.)
                .px(18.)
                .center_y()
                .gap(12.)
                .child(label("Sequence", 14., 600., LIGHT))
                .child(mono(format!("{} clips", t.clips.len()), 12., MINT))
                .child(spacer())
                .child(mono(format!("{a} × {b}   {:.2} fps", t.fps), 11., DIM)),
        )
        .child(col().size(w, h - 86.).center().child(view))
        .child(row().h(44.).px(16.).center_y().child(label(
            if st.message.is_empty() {
                "Drag clip edges to trim   ·   S to split   ·   Space to play".into()
            } else {
                abbreviated(&st.message, ((w - 32.) / 7.) as usize)
            },
            12.,
            500.,
            if st.message.is_empty() { DIM } else { MINT },
        )))
}
fn step(
    name: &'static str,
    value: String,
    action: impl Fn(&mut State, i32) + Copy + 'static,
) -> El {
    row()
        .w_full()
        .center_y()
        .gap(6.)
        .child(label(name, 12., 500., DIM))
        .child(spacer())
        .child(btn(&format!("less-{name}"), "−", move |s| action(s, -1)))
        .child(mono(value, 12., LIGHT))
        .child(btn(&format!("more-{name}"), "+", move |s| action(s, 1)))
}
pub fn inspector(s: &State, h: f32) -> El {
    let st = &s.studio;
    let t = &st.doc;
    let i = st.index;
    let mut pane = col()
        .key(format!("seq-tools{}", st.tab))
        .scroll(ScrollSpec::default())
        .w(RIGHT)
        .h(h - 63.)
        .px(PAD)
        .py(7.)
        .gap(11.);
    match st.tab {
        0 => {
            if let Some(part) = t.clips.get(i) {
                pane = pane
                    .child(heading(&format!("{:02}   {}", i + 1, short(&part.source))))
                    .child(mono(
                        format!(
                            "{:.2} s   ·   {:.2} fps",
                            part.len_at(t.fps) as f64 / t.fps,
                            part.fps
                        ),
                        12.,
                        MINT,
                    ))
                    .child(step("Speed", format!("{}×", part.speed), move |s, d| {
                        let speed = s.studio.doc.clips[i].speed;
                        let rates = [0.25, 0.5, 0.75, 1., 1.25, 1.5, 2., 3., 4., 6., 8.];
                        let next = if d > 0 {
                            rates.into_iter().find(|&v| v > speed)
                        } else {
                            rates.into_iter().rev().find(|&v| v < speed)
                        };
                        if let Some(speed) = next {
                            s.studio.change(Change::Speed { index: i, speed });
                        }
                    }))
                    .child(step("In frame", part.start.to_string(), move |s, d| {
                        s.studio.change(Change::Trim {
                            index: i,
                            start: Some(
                                s.studio.doc.clips[i]
                                    .start
                                    .saturating_add_signed(d as isize),
                            ),
                            end: None,
                        })
                    }))
                    .child(step(
                        "Out (exclusive)",
                        part.end.to_string(),
                        move |s, d| {
                            s.studio.change(Change::Trim {
                                index: i,
                                end: Some(
                                    s.studio.doc.clips[i].end.saturating_add_signed(d as isize),
                                ),
                                start: None,
                            })
                        },
                    ))
                    .child(step(
                        "Clip audio",
                        format!("{}%", part.volume),
                        move |s, d| {
                            s.studio.change(Change::Volume {
                                index: i,
                                volume: (s.studio.doc.clips[i].volume + d as f32 * 5.)
                                    .clamp(0., 200.),
                            })
                        },
                    ))
                    .child(line());
                if i + 1 < t.clips.len() {
                    pane = pane
                        .child(heading("Transition to next clip"))
                        .child(segment(
                            "join",
                            ["Cut", "Fade", "Wipe", "Dip"],
                            part.join.kind as u8,
                            |s, k| {
                                let st = &mut s.studio;
                                let i = st.index;
                                let Some(c) = st.doc.clips.get(i) else { return };
                                let Some(next) = st.doc.clips.get(i + 1) else {
                                    return;
                                };
                                let len = c.len_at(st.doc.fps).min(next.len_at(st.doc.fps));
                                let frames = if c.join.frames > 0 {
                                    c.join.frames
                                } else {
                                    ((st.doc.fps * 0.5).round() as usize).min(len / 3).max(1)
                                };
                                st.transition(
                                    [Kind::Cut, Kind::Dissolve, Kind::Wipe, Kind::Dip][k as usize],
                                    frames,
                                );
                            },
                        ));
                    if part.join.kind != Kind::Cut {
                        pane = pane.child(step(
                            "Overlap",
                            format!("{} f", part.join.frames),
                            move |s, d| {
                                let j = s.studio.doc.clips[i].join;
                                s.studio
                                    .transition(j.kind, j.frames.saturating_add_signed(d as isize));
                            },
                        ));
                    }
                } else {
                    pane = pane.child(label("Add another clip for a transition.", 12., 450., DIM));
                }
                pane = pane
                    .child(heading("Keyframe easing"))
                    .child(segment(
                        "sequence-ease",
                        ["Smooth", "Linear", "In", "Out", "Hold"],
                        part.edit.easing,
                        |s, i| {
                            s.studio.change(Change::Motion {
                                index: s.studio.index,
                                easing: Some(i),
                                blur: None,
                            })
                        },
                    ))
                    .child(heading("Camera motion blur"))
                    .child(segment(
                        "sequence-blur",
                        ["Off", "90°", "180°", "360°"],
                        part.edit.blur,
                        |s, i| {
                            s.studio.change(Change::Motion {
                                index: s.studio.index,
                                easing: None,
                                blur: Some(i),
                            })
                        },
                    ));
                pane = pane.child(btn("remove-part", "Remove from timeline", move |s| {
                    s.studio.change(Change::Remove { index: i })
                }));
            } else {
                pane = pane.child(heading("No clips yet")).child(label(
                    "Select a video in Media to begin.",
                    12.,
                    450.,
                    DIM,
                ));
            }
        }
        1 => {
            pane = pane
                .child(heading("Sequence music"))
                .child(btn_music(t.music.is_some()));
            if let Some(m) = &t.music {
                pane = pane
                    .child(label(project_title(&m.path, 29), 13., 550., 0xcbbcff))
                    .child(step("Volume", format!("{}%", m.volume), |s, d| {
                        s.studio.update(|t| {
                            if let Some(m) = &mut t.music {
                                m.volume = (m.volume + 5. * d as f64).clamp(0., 200.)
                            }
                        })
                    }))
                    .child(step("Start", format!("{:.2}s", m.start), |s, d| {
                        s.studio.update(|t| {
                            if let Some(m) = &mut t.music {
                                m.start = (m.start + 0.1 * d as f64).max(0.)
                            }
                        })
                    }))
                    .child(step("Fade in", format!("{:.1}s", m.fade_in), |s, d| {
                        s.studio.update(|t| {
                            if let Some(m) = &mut t.music {
                                m.fade_in = (m.fade_in + 0.1 * d as f64).max(0.)
                            }
                        })
                    }))
                    .child(step("Fade out", format!("{:.1}s", m.fade_out), |s, d| {
                        s.studio.update(|t| {
                            if let Some(m) = &mut t.music {
                                m.fade_out = (m.fade_out + 0.1 * d as f64).max(0.)
                            }
                        })
                    }))
                    .child(label("Drag the purple edges to trim.", 12., 450., DIM))
                    .child(btn("remove-music", "Remove music", |s| {
                        s.studio.change(Change::ClearMusic)
                    }));
            } else {
                pane = pane.child(label("Music starts at the playhead.", 12., 450., DIM));
            }
        }
        _ => {
            let o = t.output;
            let (w, h) = o.edit().dimensions(false);
            pane = pane
                .child(heading("Canvas"))
                .child(segment(
                    "canvas",
                    ["16:9", "9:16", "1:1", "360°"],
                    o.format,
                    |s, n| s.studio.update(|t| t.output.format = n),
                ))
                .child(segment(
                    "size",
                    ["720", "1080", "1440", "4K"],
                    [0, 1, 3, 2][o.size as usize],
                    |s, n| {
                        s.studio
                            .update(|t| t.output.size = [0, 1, 3, 2][n as usize])
                    },
                ))
                .child(segment("codec", ["H.264", "HEVC"], o.hevc as u8, |s, n| {
                    s.studio.update(|t| t.output.hevc = n == 1)
                }))
                .child(segment(
                    "encoder",
                    ["Software", "Hardware"],
                    o.hardware as u8,
                    |s, n| s.studio.update(|t| t.output.hardware = n == 1),
                ))
                .child(segment(
                    "quality",
                    ["Draft", "Balanced", "Master"],
                    o.quality,
                    |s, n| s.studio.update(|t| t.output.quality = n),
                ))
                .child(mono(
                    format!("{w} × {h}   ·   {:.2} s", t.total() as f64 / t.fps),
                    13.,
                    MINT,
                ))
                .child(label("One MP4 in the project folder", 12., 450., DIM));
        }
    }
    col()
        .size(RIGHT, h)
        .fill(c(PANEL))
        .child(row().w_full().h(60.).center().child(segment(
            "seq-tab",
            ["Clip", "Music", "Output"],
            st.tab,
            |s, n| s.studio.tab = n,
        )))
        .child(line())
        .child(pane)
}
fn drag(s: &mut State, d: &mut Drag) {
    let st = &mut s.studio;
    if d.cancelled || d.escaped {
        st.ghost = None;
        return;
    }
    let spans = st.doc.spans();
    if spans.is_empty() {
        return;
    }
    let to_frame = |x: f32| st.left + (x.clamp(0., d.w) / d.w * st.span() as f32) as usize;
    let f = to_frame(d.x).min(st.doc.total() - 1);
    let span = st.span();
    let left = st.left;
    let at = |f: usize| (f as f32 - left as f32) / span as f32 * d.w;
    let hit = |f| {
        spans
            .windows(2)
            .take_while(|pair| f >= (pair[0].end + pair[1].start) / 2)
            .count()
    };
    if d.phase == Phase::Down {
        st.stop();
        let i = hit(f);
        d.data = 0.;
        if (29.0..99.).contains(&d.y) {
            st.index = i;
            st.tab = 0;
            let first = if i == 0 {
                0
            } else {
                (spans[i].start + spans[i - 1].end) / 2
            };
            let last = if i + 1 == spans.len() {
                spans[i].end
            } else {
                (spans[i].end + spans[i + 1].start) / 2
            };
            d.data = if (d.x - at(first)).abs() < 10. {
                1.
            } else if (at(last) - d.x).abs() < 10. {
                2.
            } else {
                3.
            };
        } else if (102.0..137.).contains(&d.y)
            && let Some(m) = &st.doc.music
        {
            let a = at((m.start * st.doc.fps) as usize);
            let b = at(((m.start + m.duration) * st.doc.fps) as usize).min(d.w);
            if d.x >= a - 2. && d.x <= b + 2. {
                st.tab = 1;
                d.data = if d.x - a < 10. {
                    4.
                } else if b - d.x < 10. {
                    5.
                } else {
                    6.
                };
            }
        }
    }
    if d.data == 0. {
        st.index = hit(f);
        st.seek(f);
        return;
    }
    let i = st.index;
    let c = &st.doc.clips[i];
    let dt = d.dx as f64 / d.w as f64 * st.span() as f64 / st.doc.fps;
    let delta = (dt * c.fps * c.speed).round() as isize;
    let start = c.start.saturating_add_signed(delta).min(c.end - 1);
    let end = c
        .end
        .saturating_add_signed(delta)
        .clamp(c.start + 1, c.frames);
    let mode = d.data as u8;
    if d.phase == Phase::Move {
        let name = match mode {
            1 => format!("In  {start}"),
            2 => format!("Out  {end}"),
            3 => format!("Move to {}", hit(f) + 1),
            _ => format!("Music  {dt:+.2}s"),
        };
        st.ghost = Some((d.window[0], name));
        return;
    }
    if d.phase != Phase::Up {
        return;
    }
    st.ghost = None;
    if d.dx.abs() < 3. {
        st.seek(f);
        return;
    }
    match mode {
        1 | 2 => {
            st.change(Change::Trim {
                index: i,
                start: (mode == 1).then_some(start),
                end: (mode == 2).then_some(end),
            });
            if st.message.is_empty() {
                let p = st.doc.spans()[i];
                st.seek(if mode == 1 { p.start } else { p.end - 1 });
            }
        }
        3 => {
            let to = hit(f);
            if i != to {
                st.change(Change::Move { index: i, to });
            }
        }
        _ => {
            if let Some(m) = &st.doc.music {
                let mut m = m.clone();
                match mode {
                    4 => {
                        let diff = dt.clamp(-m.offset.min(m.start), (m.duration - 0.001).max(0.));
                        m.offset += diff;
                        m.start += diff;
                        m.duration -= diff;
                    }
                    5 => {
                        m.duration = (m.duration.min(st.doc.total() as f64 / st.doc.fps - m.start)
                            + dt)
                            .max(0.001)
                    }
                    _ => m.start = (m.start + dt).max(0.),
                }
                st.change(Change::Music {
                    path: m.path,
                    start: Some(m.start),
                    offset: Some(m.offset),
                    duration: Some(m.duration),
                    volume: Some(m.volume),
                    fade_in: Some(m.fade_in),
                    fade_out: Some(m.fade_out),
                });
            }
        }
    }
}
pub fn timeline(s: &State, w: f32) -> El {
    let st = &s.studio;
    let t = &st.doc;
    let width = w - 40.;
    let total = t.total();
    let span = st.span();
    let at = |f: usize| (f as f32 - st.left as f32) / span as f32 * width;
    let controls = row()
        .w_full()
        .h(54.)
        .px(20.)
        .gap(8.)
        .center_y()
        .child(mono(timestamp(st.frame, t.fps), 14., MINT))
        .child(mono(format!("/ {}", timestamp(total, t.fps)), 12., DIM))
        .child(spacer())
        .child(tool(
            "seq-audio",
            "Monitor audio",
            if st.muted { &MUTE } else { &SOUND },
            |s| s.studio.mute(),
        ))
        .child(tool("seq-prev", "Previous frame", &BACK, |s| {
            s.studio.seek(s.studio.frame.saturating_sub(1))
        }))
        .child(
            base("seq-play", "Play sequence")
                .size(36., 36.)
                .radius(18.)
                .fill(c(MINT))
                .child(icon(if st.playing.is_some() { &PAUSE } else { &PLAY }, 18.).color(c(INK)))
                .on_press(|s: &mut State| s.studio.toggle()),
        )
        .child(tool("seq-next", "Next frame", &NEXT, |s| {
            s.studio.seek(s.studio.frame + 1)
        }))
        .child(spacer())
        .child(btn("split", "Split  S", |s| s.studio.split()))
        .child(btn("seq-music", "+ Music", |s| s.studio.tab = 1))
        .child(btn("zoom-out", "−", |s| s.studio.scale(false)))
        .child(mono(format!("{}×", st.zoom), 11., DIM))
        .child(btn("zoom-in", "+", |s| s.studio.scale(true)));
    let mut bar = el()
        .key("sequence-track")
        .size(width, 144.)
        .cursor(Cursor::Pointer)
        .on_drag(|s: &mut State, d: &mut Drag, _| drag(s, d));
    for k in 0..=10 {
        let x = k as f32 * width / 10.;
        let f = st.left + span * k / 10;
        bar = bar
            .child(
                mono(format!("{:.2}s", f as f64 / t.fps), 10., DIM)
                    .absolute(x.min(width - 48.), 1.),
            )
            .child(el().size(1., 112.).absolute(x, 19.).fill(c(LINE)));
    }
    let spans = t.spans();
    if total == 0 {
        bar = bar.child(
            row()
                .size(width, 67.)
                .absolute(0., 28.)
                .center()
                .radius(6.)
                .fill(c(FAINT))
                .border(1., c(LINE))
                .child(label("+   Drop project videos here", 14., 600., MINT)),
        );
    }
    for (i, p) in spans.iter().enumerate() {
        let cut = &t.clips[i];
        let x = if i == 0 {
            0.
        } else {
            at((p.start + spans[i - 1].end) / 2)
        };
        let y = if i + 1 == spans.len() {
            at(p.end)
        } else {
            at((p.end + spans[i + 1].start) / 2)
        };
        let a = x.max(0.);
        let len = y.min(width) - a - 2.;
        if len < 1. {
            continue;
        }
        let selected = i == st.index;
        let accent = if selected { MINT } else { BLUE };
        let mut tile = row()
            .size(len, 67.)
            .absolute(a, 29.)
            .radius(6.)
            .gap(9.)
            .center_y()
            .px(12.)
            .fill(c(if selected { 0x20463f } else { 0x243650 }))
            .border(if selected { 2. } else { 1. }, c(accent));
        if len > 206.
            && let Some(item) = s.items.iter().find(|v| v.path == cut.source)
        {
            tile = tile.child(
                el().size(78., 45.)
                    .radius(4.)
                    .pixels_fit(&item.cover, SurfaceFit::Fill),
            );
        }
        if len > 102. {
            tile = tile.child(
                col()
                    .gap(6.)
                    .child(label(
                        abbreviated(
                            &format!("{:02}  {}", i + 1, short(&cut.source)),
                            if len > 245. { 18 } else { 11 },
                        ),
                        12.,
                        600.,
                        LIGHT,
                    ))
                    .child(mono(
                        format!(
                            "{:.2} s  ·  {}×",
                            (p.end - p.start) as f64 / t.fps,
                            t.clips[i].speed
                        ),
                        11.,
                        accent,
                    )),
            );
        } else if len > 35. {
            tile = tile.child(mono(format!("{}", i + 1), 11., accent));
        }
        bar = bar.child(tile);
        if len > 23. {
            for pos in [x + 4., y - 9.] {
                if pos >= 0. && pos < width - 3. {
                    bar = bar.child(
                        el().absolute(pos, 48.)
                            .size(3., 28.)
                            .radius(1.5)
                            .fill(c(accent)),
                    );
                }
            }
        }
        if cut.join.frames > 0 && y > 20. && y < width - 20. {
            let title = match cut.join.kind {
                Kind::Dissolve => "Fade",
                Kind::Wipe => "Wipe",
                _ => "Dip",
            };
            bar = bar.child(
                row()
                    .size(42., 19.)
                    .absolute(y - 21., 19.)
                    .center()
                    .radius(5.)
                    .fill(c(0xf2c280))
                    .child(label(title, 10., 650., INK)),
            );
        }
    }
    bar = bar.child(
        el().size(width, 32.)
            .absolute(0., 103.)
            .radius(5.)
            .fill(c(0x262432)),
    );
    if let Some(m) = &t.music {
        let a = at((m.start * t.fps) as usize).max(0.);
        let b = at(((m.start + m.duration) * t.fps) as usize).min(width);
        if b > a {
            let mut song = row()
                .size(b - a, 32.)
                .absolute(a, 103.)
                .px(12.)
                .radius(5.)
                .center_y()
                .fill(c(0x55447b))
                .border(1., c(0xb19be5));
            if b - a > 130. {
                song = song.child(label(
                    project_title(&m.path, ((b - a - 25.) / 8.) as usize),
                    12.,
                    550.,
                    LIGHT,
                ));
            }
            bar = bar.child(song);
            if b - a > 18. {
                for x in [a + 4., b - 7.] {
                    bar = bar.child(el().size(3., 17.).absolute(x, 111.).fill(c(0xdbcaff)));
                }
            }
        }
    } else {
        bar = bar.child(
            label("Music   ·   Add a soundtrack in Music", 12., 500., 0xbba5e0).absolute(12., 111.),
        );
    }
    let x = at(st.frame).clamp(0., width);
    bar = bar
        .child(el().size(2., 122.).absolute(x, 15.).fill(c(LIGHT)))
        .child(
            el().size(10., 7.)
                .absolute(x - 4., 12.)
                .radius(3.)
                .fill(c(LIGHT)),
        );
    let pan = el()
        .key("seq-pan")
        .size(width, 12.)
        .radius(5.)
        .fill(c(BG))
        .child(
            el().size(width * span as f32 / total.max(1) as f32, 12.)
                .absolute(width * st.left as f32 / total.max(1) as f32, 0.)
                .radius(5.)
                .fill(c(LINE)),
        )
        .on_drag(move |s: &mut State, d: &mut Drag, _| {
            s.studio.left = ((d.x / d.w * total as f32) as usize)
                .saturating_sub(span / 2)
                .min(total.saturating_sub(span));
        });
    col().size(w,HEIGHT).fill(c(PANEL)).child(controls).child(col().px(20.).gap(4.).child(bar).child(pan)
        .child(label("Drag to reorder    ·    Trim at either edge    ·    Click the ruler to seek    ·    Scroll the bottom bar when zoomed",11.,450.,DIM)))
}
