use super::*;
use rosmo::sequence::AudioSettings;
const PAGE: usize = 3;

pub(super) fn page(lane: usize) -> usize {
    lane / PAGE * PAGE
}
pub(super) fn extra(s: &State) -> f32 {
    let st = &s.studio;
    st.doc
        .more_music
        .len()
        .saturating_sub(page(st.lane))
        .min(PAGE - 1) as f32
        * 34.
}

pub(super) fn panel(s: &State, mut pane: El) -> El {
    let st = &s.studio;
    let lane = st.lane;
    let t = &st.doc;
    pane = pane
        .child(heading("Sequence audio"))
        .child(btn_music(false));
    let Some(m) = t.layer(lane) else {
        return pane.child(label(
            "Or detach sound from a shot in Clip.",
            12.,
            450.,
            DIM,
        ));
    };
    let count = t.more_music.len() + 1;
    let muted = m.muted;
    let color = if m.clock.is_some() { MINT } else { 0xcbbcff };
    pane = pane
        .child(step(
            "Layer",
            format!("{} / {count}", lane + 1),
            move |s, d| s.studio.lane = lane.saturating_add_signed(d as isize).min(count - 1),
        ))
        .child(label(project_title(&m.path, 29), 13., 550., color))
        .child(btn(
            "mute-layer",
            if muted { "Unmute layer" } else { "Mute layer" },
            move |s| {
                s.studio.change(Change::Audio {
                    lane,
                    settings: AudioSettings {
                        muted: Some(!muted),
                        ..Default::default()
                    },
                })
            },
        ));
    let fps = t.fps;
    for (title, value) in [
        ("Volume", m.volume),
        ("Start", m.start),
        ("Source in", m.offset),
        ("Duration", m.duration),
        ("Fade in", m.fade_in),
        ("Fade out", m.fade_out),
    ] {
        let volume = title == "Volume";
        let display = if volume {
            format!("{value:.0}%")
        } else {
            format!("{value:.3} s")
        };
        pane = pane.child(step(title, display, move |s, d| {
            let mut settings = AudioSettings::default();
            let v = Some((value + d as f64 / fps).max(0.));
            match title {
                "Volume" => settings.volume = Some((value + 5. * d as f64).clamp(0., 200.)),
                "Start" => settings.start = v,
                "Source in" => settings.offset = v,
                "Duration" => settings.duration = v,
                "Fade in" => settings.fade_in = v,
                _ => settings.fade_out = v,
            }
            s.studio.change(Change::Audio { lane, settings })
        }));
    }
    pane.child(line())
        .child(btn("audio-to-head", "Start at playhead", move |s| {
            s.studio.change(Change::Audio {
                lane,
                settings: AudioSettings {
                    start: Some(s.studio.frame as f64 / fps),
                    ..Default::default()
                },
            })
        }))
        .child(btn("split-audio", "Split audio at playhead", move |s| {
            s.studio.change(Change::SplitAudio {
                lane,
                frame: s.studio.frame,
            })
        }))
        .child(btn("remove-audio", "Remove layer", move |s| {
            s.studio.change(Change::RemoveAudio { lane })
        }))
}

pub(super) fn lanes(s: &State, mut bar: El, width: f32, y: f32, at: impl Fn(usize) -> f32) -> El {
    let st = &s.studio;
    let t = &st.doc;
    let first = page(st.lane);
    for row in 0..PAGE {
        let lane = first + row;
        if lane > t.more_music.len() {
            break;
        }
        let y = y + 34. * row as f32;
        bar = bar.child(
            el().size(width, 32.)
                .absolute(0., y)
                .radius(5.)
                .fill(c(0x262432)),
        );
        let Some(m) = t.layer(lane) else {
            return bar.child(
                label(
                    "Audio   ·   Add music or detach clip sound",
                    12.,
                    500.,
                    0xbba5e0,
                )
                .absolute(12., y + 8.),
            );
        };
        let x = |seconds: f64| at((seconds * t.fps) as usize).clamp(0., width);
        let a = x(m.start);
        let b = x(m.start + m.duration);
        if b <= a {
            continue;
        }
        let (fill, edge) = if m.muted || m.volume == 0. {
            (0x393944, DIM)
        } else if m.clock.is_some() {
            (0x235451, MINT)
        } else {
            (0x55447b, 0xb19be5)
        };
        let selected = st.tab == 1 && lane == st.lane;
        let mut song = el()
            .size(b - a, 32.)
            .absolute(a, y)
            .radius(5.)
            .fill(c(fill))
            .border(
                if selected { 2. } else { 1. },
                c(if selected { LIGHT } else { edge }),
            );
        if b - a > 130. {
            let title = project_title(&m.path, ((b - a - 92.) / 8.) as usize);
            let gain = if m.muted {
                "Muted".into()
            } else {
                format!("{:.0}%", m.volume)
            };
            song = song.child(
                label(
                    format!("{}  ·  {gain}   {title}", lane + 1),
                    12.,
                    550.,
                    LIGHT,
                )
                .absolute(13., 8.),
            );
        }
        bar = bar.child(song);
        if b - a > 18. {
            for p in [a + 4., b - 7.] {
                bar = bar.child(el().size(3., 17.).absolute(p, y + 8.).fill(c(edge)));
            }
            for (start, end) in [
                (a, x(m.start + m.fade_in)),
                (x(m.start + m.duration - m.fade_out), b),
            ] {
                if end - start > 1. {
                    bar = bar.child(
                        el().size(end - start, 3.)
                            .absolute(start, y + 27.)
                            .fill(c(edge)),
                    );
                }
            }
        }
    }
    bar
}
