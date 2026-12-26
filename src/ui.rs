pub(crate) mod captions;
pub(crate) mod connection;
mod fx;
pub mod guide;
pub(crate) mod keys;
pub(crate) mod markers;
mod repair;
mod sequence;
use crate::{
    color::DJI_LUT,
    edit::{Edit, wrap},
    state::State,
};
use rune::{
    Color, Cursor, Cx, Drag, El, FileDialogOptions, Icon, Phase, ScrollSpec, SurfaceFit, Tx, col,
    el, icon, row, text, tok::TextStyle,
};
use std::{path::Path, sync::atomic::Ordering};

#[derive(Clone, Copy)]
struct Scope {
    index: Option<usize>,
    start: usize,
    end: usize,
    frame: usize,
    fps: f64,
}
impl Scope {
    fn current(s: &State) -> Option<Self> {
        if s.studio.active {
            let st = &s.studio;
            let (i, frame) = st.doc.locate(st.frame, st.index)?;
            let c = &st.doc.clips[i];
            Some(Self {
                index: Some(i),
                start: c.start,
                end: c.end,
                frame,
                fps: c.fps,
            })
        } else {
            Some(Self {
                index: None,
                start: s.edit.start,
                end: s.edit.end,
                frame: s.frame,
                fps: s.fps() as f64,
            })
        }
    }
    fn edit(self, s: &State) -> &Edit {
        match self.index {
            Some(i) => &s.studio.doc.clips[i].edit,
            None => &s.edit,
        }
    }
    fn jump(self, s: &mut State, f: usize) {
        let f = f.clamp(self.start, self.end - 1);
        if let Some(i) = self.index {
            let st = &mut s.studio;
            let t = &st.doc;
            let out = t.spans()[i].start + t.clips[i].local_frame(f, t.fps);
            st.index = i;
            st.seek(out);
        } else {
            s.seek(f)
        }
    }
    fn message(self, s: &mut State, text: &str) {
        if self.index.is_some() {
            s.studio.message = text.into()
        } else {
            s.status = text.into()
        }
    }
}

const BG: u32 = 0x101115;
const PANEL: u32 = 0x191b20;
const FAINT: u32 = 0x24272e;
const LINE: u32 = 0x30343d;
const LIGHT: u32 = 0xf0f1f5;
const DIM: u32 = 0xa1a7b4;
const BLUE: u32 = 0x7ebaff;
const MINT: u32 = 0x73efd1;
const INK: u32 = 0x102923;
const LEFT: f32 = 232.;
const RIGHT: f32 = 292.;
const PAD: f32 = 18.;
const TRACK: f32 = RIGHT - PAD * 2.;

macro_rules! glyph{
    ($name:ident,$path:literal)=>{
        static $name:Icon=Icon{name:stringify!($name),view:24.,body:concat!(r#"<path fill="none" stroke="currentColor" stroke-linejoin="round" stroke-linecap="round" stroke-width="1.8" d=""#,$path,r#""/>"#)};
    }
}
glyph!(FLAG, "M5 21V4m0 1c5-5 9 4 15-1v10c-6 5-10-4-15 1");
glyph!(
    LOGO,
    "M12 2a10 10 0 1 0 0 20a10 10 0 1 0 0-20M2 12c2-8 18-8 20 0C20 20 4 20 2 12Zm10-10c-7 4-7 16 0 20 7-4 7-16 0-20Z"
);
glyph!(FOLDER, "M2 6V4h8l3 3h9v13H2ZM2 10h20");
glyph!(ADD, "M12 4v16M4 12h16");
glyph!(UNDO, "M8 4 3 9l5 5M3 9h11a6 6 0 0 1 0 12h-3");
glyph!(REDO, "M16 4l5 5-5 5m5-5H10a6 6 0 0 0 0 12h3");
glyph!(UP, "M12 16V3m-5 5 5-5 5 5M4 15v5h16v-5");
glyph!(BACK, "M5 5v14m14-14L9 12l10 7V5Z");
glyph!(NEXT, "M19 5v14M5 5l10 7-10 7V5Z");
glyph!(KEY, "M12 2 22 12 12 22 2 12Z");
glyph!(SOUND, "M3 9h4l6-5v16l-6-5H3Zm13-1q4 4 0 8m3-11q6 7 0 14");
glyph!(MUTE, "M3 9h4l6-5v16l-6-5H3Zm13 1 6 5m0-5-6 5");
glyph!(
    CAM,
    "M3 7h4l2-3h6l2 3h4v13H3ZM16 13a4 4 0 1 1-8 0 4 4 0 1 1 8 0"
);
glyph!(COMPARE, "M12 2v20M9 5H3v14h6m6-14h6v14h-6");
glyph!(FRAME, "M3 9V4h5m8 0h5v5m0 6v5h-5m-8 0H3v-5m6-3h6m-3-3v6");
glyph!(RESET, "M3 4v6h6m-6 0a9 9 0 1 1 1 7");
static PLAY: Icon = Icon {
    name: "play",
    view: 24.,
    body: r#"<path fill="currentColor" d="M6 3v18l15-9Z"/>"#,
};
static PAUSE: Icon = Icon {
    name: "pause",
    view: 24.,
    body: r#"<path fill="currentColor" d="M5 4h5v16H5zm9 0h5v16h-5Z"/>"#,
};

fn c(rgb: u32) -> Color {
    Color::srgb(rgb)
}
fn label(t: impl Into<String>, size: f32, weight: f32, color: u32) -> El {
    text(t.into())
        .font(TextStyle::new(size, weight))
        .color(c(color))
}
fn mono(t: impl Into<String>, size: f32, color: u32) -> El {
    text(t.into())
        .font(TextStyle::new(size, 500.).mono())
        .color(c(color))
}
fn heading(t: &str) -> El {
    label(t, 14., 600., LIGHT)
}
fn line() -> El {
    el().h(1.).w_full().fill(c(LINE))
}
fn spacer() -> El {
    el().grow(1.)
}
fn base(key: &str, name: &str) -> El {
    row()
        .key(key.to_owned())
        .role("button")
        .label(name.to_owned())
        .focusable(true)
        .cursor(Cursor::Pointer)
        .center()
        .radius(6.)
        .h(30.)
        .gap(6.)
        .hover(c(0x383c46))
        .press(c(LINE))
}
fn btn(key: &str, name: &str, f: impl Fn(&mut State) + 'static) -> El {
    base(key, name)
        .px(10.)
        .fill(c(FAINT))
        .child(label(name, 12., 500., LIGHT))
        .on_press(f)
}
fn tool(key: &str, name: &str, glyph: &'static Icon, f: impl Fn(&mut State) + 'static) -> El {
    base(key, name)
        .w(30.)
        .child(icon(glyph, 16.).color(c(LIGHT)))
        .on_press(f)
}
fn primary(key: &str, name: &str) -> El {
    base(key, name)
        .px(15.)
        .h(34.)
        .fill(c(MINT))
        .hover(c(0xa2ffe6))
        .child(icon(&UP, 16.).color(c(INK)))
        .child(label(name, 13., 600., INK))
}
fn choose(s: &mut State, tx: &mut Tx) {
    s.pause();
    tx.open_files(
        FileDialogOptions {
            title: "Import Osmo 360 footage".into(),
            filters: vec![(
                "Osmo 360".into(),
                ["osv", "OSV", "mp4", "MP4", "mov", "MOV"]
                    .map(String::from)
                    .to_vec(),
            )],
            ..Default::default()
        },
        |s: &mut State, result, _| match result {
            Ok(Some(files)) => s.import(&files),
            Err(e) => {
                s.project_error = e.to_string();
                s.status = e.to_string()
            }
            _ => {}
        },
    );
}
fn folder(s: &mut State, tx: &mut Tx) {
    s.pause();
    tx.open_folder(
        FileDialogOptions {
            title: "Open project folder".into(),
            ..Default::default()
        },
        |s: &mut State, result, _| match result {
            Ok(Some(p)) => s.open_folder(&p),
            Err(e) => {
                s.project_error = e.to_string();
                s.status = e.to_string()
            }
            _ => {}
        },
    );
}
fn abbreviated(value: &str, n: usize) -> String {
    if value.chars().count() <= n {
        value.to_owned()
    } else {
        let suffix: String = value
            .chars()
            .rev()
            .take(n - 1)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("…{suffix}")
    }
}
fn project_title(path: &Path, n: usize) -> String {
    abbreviated(&path.file_name().unwrap_or_default().to_string_lossy(), n)
}
fn choose_parent(s: &mut State, tx: &mut Tx) {
    if s.project_parent.is_some() {
        s.project_parent = None;
        return;
    }
    tx.open_folder(
        FileDialogOptions {
            title: "Choose a parent folder for the new project".into(),
            ..Default::default()
        },
        |s: &mut State, result, _| match result {
            Ok(Some(p)) => s.project_parent = Some(p),
            Err(e) => s.project_error = e.to_string(),
            _ => {}
        },
    );
}
fn projects(s: &State, w: f32, h: f32) -> El {
    let width = (w - 148.).min(940.);
    let half = (width - 18.) / 2.;
    let mut bar = row()
        .h(64.)
        .w_full()
        .px(26.)
        .center_y()
        .gap(10.)
        .fill(c(PANEL))
        .child(icon(&LOGO, 29.).color(c(MINT)))
        .child(label("rosmo", 22., 650., LIGHT))
        .child(spacer());
    bar = bar.child(btn("help", "Guide", |s| guide::open(s, 0)));
    if let Some(p) = &s.project {
        bar = bar.child(btn(
            "resume",
            &format!("Return to {}", project_title(p, 32)),
            |s| s.projects = false,
        ));
    }
    let card = || {
        col()
            .size(half, 196.)
            .px(22.)
            .py(20.)
            .gap(12.)
            .radius(12.)
            .fill(c(PANEL))
            .border(1., c(LINE))
    };
    let new = card()
        .child(
            row()
                .gap(10.)
                .center_y()
                .child(icon(&ADD, 21.).color(c(MINT)))
                .child(label("New project", 18., 600., LIGHT)),
        )
        .child(label(
            "Add clips from anywhere. Originals stay in place.",
            13.,
            450.,
            DIM,
        ))
        .child(
            rune::text_input(&s.project_name, TextStyle::new(14., 450.))
                .single_line()
                .key("project-name")
                .w_full()
                .h(38.)
                .px(12.)
                .align_y(rune::Align::Center)
                .radius(6.)
                .fill(c(BG))
                .border(1., c(LINE))
                .placeholder("Project name", c(DIM))
                .color(c(LIGHT))
                .on_edit(|s: &mut State| &mut s.project_name),
        )
        .child(
            row()
                .w_full()
                .center_y()
                .gap(10.)
                .child(
                    base("project-parent", "Change project location")
                        .child(icon(&FOLDER, 15.).color(c(DIM)))
                        .child(label(
                            s.project_parent
                                .as_deref()
                                .map(|p| project_title(p, 16))
                                .unwrap_or_else(|| "Documents / Rosmo".into()),
                            12.,
                            500.,
                            LIGHT,
                        ))
                        .child(label(
                            if s.project_parent.is_some() {
                                "Reset"
                            } else {
                                "Change"
                            },
                            11.,
                            500.,
                            BLUE,
                        ))
                        .on_press(choose_parent),
                )
                .child(spacer())
                .child(
                    base("new-project", "Create project")
                        .h(35.)
                        .px(15.)
                        .fill(c(MINT))
                        .hover(c(0xa2ffe6))
                        .child(label("Create project", 13., 650., INK))
                        .on_press(State::new_project),
                ),
        );
    let open = card()
        .child(
            row()
                .gap(10.)
                .center_y()
                .child(icon(&FOLDER, 21.).color(c(BLUE)))
                .child(label("Use a folder", 18., 600., LIGHT)),
        )
        .child(label(
            "Open a project or start with a folder of footage.",
            13.,
            450.,
            DIM,
        ))
        .child(row().w_full().h(38.).gap(9.).center_y().child(mono(
            "OSV   /   MP4   /   MOV",
            12.,
            BLUE,
        )))
        .child(
            row()
                .w_full()
                .center_y()
                .child(label("Or drop a folder here", 12., 500., DIM))
                .child(spacer())
                .child(
                    base("folder", "Open folder")
                        .h(35.)
                        .px(15.)
                        .fill(c(LINE))
                        .child(icon(&FOLDER, 16.).color(c(LIGHT)))
                        .child(label("Open folder", 13., 600., LIGHT))
                        .on_press(folder),
                ),
        );
    let mut rows = col()
        .w_full()
        .h(h - 475.)
        .gap(6.)
        .key("recent")
        .scroll(ScrollSpec::default());
    if s.recent.is_empty() {
        rows = rows.child(
            col()
                .w_full()
                .h(120.)
                .gap(10.)
                .center()
                .fill(c(PANEL))
                .radius(10.)
                .child(icon(&FOLDER, 26.).color(c(DIM)))
                .child(label("Projects you open will appear here.", 14., 450., DIM)),
        );
    }
    for (i, r) in s.recent.iter().enumerate() {
        let path = r.root.clone();
        let remove = path.clone();
        let name = project_title(&path, 58);
        let count = format!("{} clip{}", r.count, if r.count == 1 { "" } else { "s" });
        rows = rows.child(
            row()
                .w_full()
                .h(70.)
                .px(12.)
                .gap(14.)
                .radius(9.)
                .center_y()
                .fill(c(PANEL))
                .child(
                    base(&format!("recent{i}"), &name)
                        .grow(1.)
                        .h(60.)
                        .px(10.)
                        .gap(16.)
                        .child(
                            icon(&FOLDER, 23.).color(c(if s.project.as_ref() == Some(&path) {
                                MINT
                            } else {
                                BLUE
                            })),
                        )
                        .child(
                            col()
                                .gap(5.)
                                .child(label(name, 15., 600., LIGHT))
                                .child(label(
                                    abbreviated(
                                        &path
                                            .strip_prefix(
                                                std::env::var_os("HOME").unwrap_or_default(),
                                            )
                                            .map(|p| format!("~/{}", p.display()))
                                            .unwrap_or_else(|_| path.display().to_string()),
                                        78,
                                    ),
                                    12.,
                                    450.,
                                    DIM,
                                )),
                        )
                        .child(spacer())
                        .child(mono(count, 12., DIM))
                        .child(label("Open  ›", 14., 550., MINT))
                        .on_press(move |s: &mut State| s.open_folder(&path)),
                )
                .child(btn(
                    &format!("forget{i}"),
                    "Hide",
                    move |s| match rosmo::library::forget(&remove) {
                        Ok(()) => s.recent.retain(|r| r.root != remove),
                        Err(e) => s.project_error = e.to_string(),
                    },
                )),
        );
    }
    let message = if s.project_error.is_empty() {
        label(
            "Each project keeps its edits and exports in its own folder.",
            14.,
            450.,
            DIM,
        )
    } else {
        label(abbreviated(&s.project_error, 107), 14., 500., 0xffb99f)
    };
    col()
        .size(w, h)
        .fill(c(BG))
        .child(bar)
        .child(line())
        .child(
            row()
                .w_full()
                .child(spacer())
                .child(
                    col()
                        .w(width)
                        .py(32.)
                        .gap(16.)
                        .child(label("Projects", 32., 650., LIGHT))
                        .child(message)
                        .child(row().gap(18.).child(new).child(open))
                        .child(
                            row()
                                .h(34.)
                                .center_y()
                                .child(label("Recent projects", 17., 600., LIGHT))
                                .child(spacer())
                                .child(label("Hide removes a shortcut only", 12., 450., DIM)),
                        )
                        .child(rows),
                )
                .child(spacer()),
        )
        .on_drop_files(|s: &mut State, files, _| s.import(files))
}
fn export_dialog(s: &mut State, _: &mut Tx, still: bool) {
    s.pause();
    let (Some(clip), Some(root)) = (&s.clip, &s.project) else {
        return;
    };
    match rosmo::library::Folder::output(root, &clip.path, still.then_some(s.frame)) {
        Ok(path) => {
            if still {
                s.still(path)
            } else {
                s.export(path)
            }
        }
        Err(e) => s.status = e.to_string(),
    }
}
fn header(s: &State) -> El {
    let mut bar = row()
        .h(60.)
        .px(18.)
        .gap(8.)
        .center_y()
        .fill(c(PANEL))
        .child(icon(&LOGO, 29.).color(c(MINT)))
        .child(label("rosmo", 22., 650., LIGHT))
        .child(el().w(1.).h(24.).mx(12.).fill(c(LINE)))
        .child(
            base("import", "Import files")
                .px(12.)
                .fill(c(LINE))
                .child(icon(&ADD, 16.).color(c(LIGHT)))
                .child(label("Import", 13., 550., LIGHT))
                .on_press(choose),
        )
        .child(
            base("projects", "Projects")
                .px(8.)
                .child(icon(&FOLDER, 17.).color(c(DIM)))
                .child(label("Projects", 13., 500., LIGHT))
                .on_press(State::manage),
        )
        .child(btn("help", "Guide", |s| guide::open(s, 0)))
        .child(btn(
            "workspace",
            if s.studio.active {
                "Clip editor"
            } else {
                "Sequence"
            },
            |s| s.workspace(!s.studio.active),
        ))
        .child(spacer());
    if s.studio.active {
        bar = bar
            .child(btn("seq-history", "History", |s| {
                s.markers = Default::default();
                s.studio.toggle_history()
            }))
            .child(spacer())
            .child(btn("seq-reload", "Reload", |s| {
                s.markers = Default::default();
                s.studio.reload()
            }))
            .child(tool("seq-undo", "Undo", &UNDO, |s| {
                s.markers = Default::default();
                s.studio.restore(false)
            }))
            .child(tool("seq-redo", "Redo", &REDO, |s| {
                s.markers = Default::default();
                s.studio.restore(true)
            }));
    } else if let Some(clip) = &s.clip {
        bar = bar
            .child(label(project_title(&clip.path, 22), 13., 550., LIGHT))
            .child(spacer())
            .child(
                tool("undo", "Undo", &UNDO, |s| {
                    s.markers = Default::default();
                    s.restore(false)
                })
                .opacity(if s.undo.is_empty() { 0.35 } else { 1. }),
            )
            .child(
                tool("redo", "Redo", &REDO, |s| {
                    s.markers = Default::default();
                    s.restore(true)
                })
                .opacity(if s.redo.is_empty() { 0.35 } else { 1. }),
            )
            .child(el().w(1.).h(20.).mx(5.).fill(c(LINE)))
            .child(
                base("photo", "Save current frame")
                    .w(34.)
                    .child(icon(&CAM, 17.).color(c(LIGHT)))
                    .on_press(|s: &mut State, tx: &mut Tx| export_dialog(s, tx, true)),
            );
    }
    if let Some(job) = &s.job {
        if job.still {
            return bar.child(label("Saving frame…", 12., 550., MINT));
        }
        bar = bar
            .child(mono(
                {
                    let percent = 100. * job.done as f64 / job.total as f64;
                    let secs = job.started.elapsed().as_secs_f64();
                    if secs > 1. && job.done > 0 {
                        let fps = job.done as f64 / secs;
                        format!(
                            "{percent:.0}% · {fps:.1} fps · {:.0}s left",
                            job.total.saturating_sub(job.done) as f64 / fps
                        )
                    } else {
                        format!("{percent:.0}%")
                    }
                },
                13.,
                MINT,
            ))
            .child(btn("cancel", "Cancel", |s| {
                if let Some(j) = &s.job {
                    j.cancel.store(true, Ordering::Relaxed)
                }
            }));
    } else if s.studio.active {
        bar = bar.child(primary("seq-export", "Export sequence").on_press(State::sequence_export));
    } else if s.clip.is_some() {
        bar = bar.child(primary("export", "Export").on_press(|s: &mut State| {
            s.pause();
            s.tab = 2
        }));
    }
    bar
}

fn library(s: &State, h: f32, w: f32, height: f32) -> El {
    let mut list = col()
        .key("library")
        .w(LEFT)
        .h(h - 85.)
        .px(10.)
        .gap(5.)
        .scroll(ScrollSpec::default());
    for (i, item) in s.items.iter().enumerate() {
        let selected = if s.studio.active {
            s.studio
                .doc
                .clips
                .get(s.studio.index)
                .is_some_and(|c| c.source == item.path)
        } else {
            Some(i) == s.selected
        };
        let stem = item.path.file_stem().unwrap().to_string_lossy();
        let parts: Vec<_> = stem.split('_').collect();
        let (title, desc) = if parts.len() >= 3 && parts[1].len() == 14 && parts[1].is_ascii() {
            let d = parts[1];
            (
                format!("CAM {}", parts[2]),
                format!("{}/{}  {}:{}", &d[4..6], &d[6..8], &d[8..10], &d[10..12]),
            )
        } else {
            (
                stem.chars().take(12).collect(),
                item.path
                    .extension()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_uppercase(),
            )
        };
        list = list.child(
            row()
                .key(format!("clip{i}"))
                .on_visible(move |s: &mut State, visible, tx| {
                    if visible {
                        s.request_cover(i);
                        tx.wake_after(std::time::Duration::from_millis(10))
                    }
                })
                .role("button")
                .label(stem.to_string())
                .focusable(true)
                .cursor(Cursor::Pointer)
                .w(LEFT - 20.)
                .h(69.)
                .px(8.)
                .gap(11.)
                .center_y()
                .radius(7.)
                .fill(c(if selected { 0x203c38 } else { PANEL }))
                .border(1., c(if selected { MINT } else { PANEL }))
                .hover(c(FAINT))
                .child(
                    el().size(88., 50.)
                        .radius(4.)
                        .fill(c(BG))
                        .pixels_fit(&item.cover, SurfaceFit::Fill),
                )
                .child(
                    col()
                        .gap(5.)
                        .child(label(title, 13., 600., if selected { MINT } else { LIGHT }))
                        .child(label(
                            if item.bad { "Unavailable".into() } else { desc },
                            11.,
                            450.,
                            DIM,
                        )),
                )
                .on_drag(move |s: &mut State, d: &mut Drag, _| {
                    sequence::library_drag(s, d, i, w, height)
                }),
        );
    }
    col()
        .size(LEFT, h)
        .fill(c(PANEL))
        .child(
            row()
                .w_full()
                .px(14.)
                .h(35.)
                .gap(6.)
                .center_y()
                .child(tool(
                    "reveal",
                    "Show project folder",
                    &FOLDER,
                    State::reveal,
                ))
                .child(label(
                    s.project
                        .as_deref()
                        .map(|p| project_title(p, 16))
                        .unwrap_or_default(),
                    13.,
                    600.,
                    MINT,
                ))
                .child(spacer())
                .child(tool("rescan", "Rescan folder", &RESET, |s| {
                    if let Some(root) = s.project.clone() {
                        s.open_folder(&root)
                    }
                })),
        )
        .child(
            row()
                .h(50.)
                .px(18.)
                .center_y()
                .child(heading("Media"))
                .child(spacer())
                .child(mono(
                    format!(
                        "{} clip{}",
                        s.items.len(),
                        if s.items.len() == 1 { "" } else { "s" }
                    ),
                    11.,
                    DIM,
                )),
        )
        .child(list)
}

fn stabilization_controls(p: El, edit: &rosmo::edit::Edit, shot: Option<usize>) -> El {
    let title = shot
        .map(|i| format!("Shot {:02}   ·   Stitching", i + 1))
        .unwrap_or_else(|| "Stitching".to_owned());
    p.child(line())
        .child(heading(&title))
        .child(segment(
            "stitch",
            ["Fixed", "Optical flow"],
            edit.flow as u8,
            move |s, i| {
                let flow = i == 1;
                if let Some(index) = shot {
                    if s.studio
                        .doc
                        .clips
                        .get(index)
                        .is_some_and(|c| c.edit.flow != flow)
                    {
                        s.studio.change(rosmo::sequence::Change::Stabilize {
                            index,
                            level: None,
                            flow: Some(flow),
                        });
                    }
                } else if s.edit.flow != flow {
                    s.change(|e| e.flow = flow)
                }
            },
        ))
        .child(heading("Stabilization"))
        .child(segment(
            "stab",
            ["Off", "Horizon", "Lock", "Smooth"],
            edit.level,
            move |s, i| {
                if let Some(index) = shot {
                    if s.studio
                        .doc
                        .clips
                        .get(index)
                        .is_some_and(|c| c.edit.level != i)
                    {
                        s.studio.change(rosmo::sequence::Change::Stabilize {
                            index,
                            level: Some(i),
                            flow: None,
                        });
                    }
                } else if s.edit.level != i
                    && let Some(c) = s.clip.clone()
                {
                    s.change(|e| e.set_level(&c.rig, i))
                }
            },
        ))
}

fn segment<const N: usize>(
    id: &'static str,
    options: [&str; N],
    active: u8,
    change: impl Fn(&mut State, u8) + Copy + 'static,
) -> El {
    let mut r = row()
        .size(TRACK, 34.)
        .padding(3.)
        .gap(3.)
        .radius(7.)
        .fill(c(BG));
    for (i, name) in options.iter().enumerate() {
        let on = active == i as u8;
        r = r.child(
            base(&format!("{id}{i}"), name)
                .w((TRACK - 3. * (N + 1) as f32) / N as f32)
                .h(28.)
                .radius(5.)
                .fill(c(if on { LINE } else { BG }))
                .child(label(*name, 12., 550., if on { MINT } else { DIM }))
                .on_press(move |s: &mut State| change(s, i as u8)),
        );
    }
    r
}
fn slider(s: &State, name: &'static str, i: usize, lo: f32, hi: f32) -> El {
    let m = &s.edit.sound;
    let v = match i {
        0..=3 if s.studio.active => s.studio.camera().map_or(lo, |p| p.2[i]),
        0..=3 => s.live.unwrap_or_else(|| s.edit.at(s.frame))[i],
        4..=10 => s.edit.grade[i - 4],
        11..=15 => s.edit.tone[i - 11],
        16 => s.edit.lut_strength,
        17 => m.original,
        18 => m.volume,
        19 => m.start,
        20 => m.offset,
        21 => m.duration,
        22 => m.fade_in,
        23 => m.fade_out,
        25 => s.edit.color.mix,
        26 => s.edit.color.shoulder,
        27 => s.edit.color.low,
        28 => s.edit.color.high,
        29..=31 => s.edit.color.bands[s.band][i - 29],
        32 => s.edit.curvature * 100.,
        34 => s.edit.bank,
        33 => s.edit.nearby(s.frame).map_or(0.32, |t| t.ease_seconds),
        24 => s.edit.nearby(s.frame).map_or(65., |t| t.smooth),
        _ => unreachable!(),
    };
    // Keep the unwrapped endpoint of a full roll adjustable.
    let (lo, hi) = if i == 2 {
        let saved = if s.studio.active {
            s.studio
                .doc
                .locate(s.studio.frame, s.studio.index)
                .map_or(v, |(index, f)| s.studio.doc.clips[index].edit.at(f)[2])
        } else {
            s.edit.at(s.frame)[2]
        };
        let limit = (saved.abs() / 180.).ceil().max(1.) * 180.;
        (-limit, limit)
    } else {
        (lo, hi)
    };
    let x = ((v - lo) / (hi - lo)).clamp(0., 1.) * TRACK;
    let origin = if lo < 0. { -lo / (hi - lo) * TRACK } else { 0. };
    let value = match i {
        0..=3 | 15 | 29 => format!("{v:.1}°"),
        4 => format!("{v:+.2} EV"),
        16..=18 | 24..=26 | 32 | 34 => format!("{v:.0}%"),
        19..=23 | 33 => format!("{v:.2} s"),
        _ => format!("{v:+.0}"),
    };
    let tint = match i {
        7 if v < 0. => 0x75adff,
        7 => 0xffb862,
        8 if v > 0. => 0xff92d7,
        24 => BLUE,
        17..=23 => 0xb19aff,
        _ => MINT,
    };
    let update = move |s: &mut State, v: f32, done: bool| {
        let m = &mut s.edit.sound;
        match i {
            0..=3 => {
                let mut cam = s.live.unwrap_or_else(|| s.edit.at(s.frame));
                cam[i] = v;
                return s.camera_drag(cam, done);
            }
            4..=10 => s.edit.grade[i - 4] = v,
            11..=15 => s.edit.tone[i - 11] = v,
            16 => s.edit.lut_strength = v,
            17 => m.original = v,
            18 => m.volume = v,
            19 => m.start = v,
            20 => {
                m.offset = v;
                m.duration = m.duration.min((hi + 0.01 - v).max(0.001))
            }
            21 => m.duration = v,
            22 => m.fade_in = v,
            23 => m.fade_out = v,
            25 => s.edit.color.mix = v,
            26 => s.edit.color.shoulder = v,
            27 => s.edit.color.low = v,
            28 => s.edit.color.high = v,
            29..=31 => s.edit.color.bands[s.band][i - 29] = v,
            32 => s.edit.curvature = v / 100.,
            34 => s.edit.bank = v,
            24 | 33 => {
                if let Some(t) = s.edit.nearest(s.frame).and_then(|n| s.edit.subject_mut(n)) {
                    if i == 24 {
                        t.smooth = v;
                    } else {
                        t.ease_seconds = v;
                    }
                    s.changed()
                }
                return;
            }
            _ => unreachable!(),
        }
        if (17..=23).contains(&i) {
            m.fade_in = m.fade_in.min(m.duration);
            m.fade_out = m.fade_out.min(m.duration);
            s.audio_changed()
        } else {
            s.changed()
        }
    };
    col()
        .w(TRACK)
        .h(44.)
        .gap(2.)
        .child(
            row()
                .center_y()
                .child(label(name, 12., 500., LIGHT))
                .child(spacer())
                .child(mono(value, 12., DIM)),
        )
        .child(
            el().key(format!("slider{i}"))
                .size(TRACK, 20.)
                .cursor(Cursor::Pointer)
                .role("slider")
                .label(name)
                .range_value(v as f64, lo as f64, hi as f64)
                .focusable(true)
                .child(
                    el().size(TRACK, 5.)
                        .absolute(0., 8.)
                        .fill(c(0x40454e))
                        .radius(2.),
                )
                .child(
                    el().size((x - origin).abs(), 5.)
                        .absolute(x.min(origin), 8.)
                        .fill(c(tint))
                        .radius(2.),
                )
                .child(
                    el().size(13., 13.)
                        .radius(6.)
                        .absolute(x - 6.5, 4.)
                        .fill(c(LIGHT)),
                )
                .on_drag(move |s: &mut State, d: &mut Drag, _| {
                    if matches!(d.phase, Phase::Down) {
                        if s.studio.active {
                            if let Some((index, _, cam)) = s.studio.camera() {
                                d.data = index as f32;
                                d.data_rect = cam;
                            }
                        } else {
                            s.begin()
                        }
                    }
                    let mut val = lo + (hi - lo) * (d.x / d.w).clamp(0., 1.);
                    if d.clicks == 2 {
                        val = match i {
                            3 | 16 | 17 | 25 => 100.,
                            18 | 24 => 65.,
                            33 => 0.32,
                            21 => hi,
                            _ => 0.,
                        }
                    }
                    if s.studio.active {
                        if d.cancelled || d.escaped {
                            s.studio.cancel_view();
                            return;
                        }
                        let mut cam = d.data_rect;
                        cam[i] = val;
                        s.studio
                            .adjust_view(d.data as usize, cam, d.phase == Phase::Up);
                        return;
                    }
                    update(s, val, matches!(d.phase, Phase::Up))
                })
                .on_step(move |s: &mut State, n, _| {
                    let val = (v + (hi - lo) * n as f32 / 100.).clamp(lo, hi);
                    if s.studio.active {
                        if let Some((index, _, mut cam)) = s.studio.camera() {
                            cam[i] = val;
                            s.studio.adjust_view(index, cam, true);
                        }
                    } else {
                        s.begin();
                        update(s, val, true);
                    }
                }),
        )
}

fn load_file(
    key: &str,
    title: &str,
    ext: &'static str,
    apply: fn(&mut State, &Path) -> anyhow::Result<()>,
) -> El {
    let caption = title.to_string();
    base(key, title)
        .px(8.)
        .fill(c(FAINT))
        .child(label(title, 12., 550., MINT))
        .on_press(move |_: &mut State, tx: &mut Tx| {
            tx.open_file(
                FileDialogOptions {
                    title: caption.clone(),
                    filters: vec![(ext.into(), vec![ext.into()])],
                    ..Default::default()
                },
                move |s: &mut State, result, _| match result {
                    Ok(Some(path)) => {
                        s.status = match apply(s, &path) {
                            Ok(()) => format!(
                                "Loaded {}",
                                path.file_name().unwrap_or_default().to_string_lossy()
                            ),
                            Err(err) => err.to_string(),
                        }
                    }
                    Err(err) => s.status = err.to_string(),
                    _ => {}
                },
            )
        })
}
fn view_controls(s: &State) -> El {
    let mut bar = row()
        .gap(4.)
        .center_y()
        .child(heading("Gyro view"))
        .child(spacer())
        .child(
            base("save-view", "Save playhead angle and keyframes")
                .px(8.)
                .fill(c(FAINT))
                .child(label("Save…", 12., 550., MINT))
                .on_press(|s: &mut State, tx: &mut Tx| {
                    let Some(clip) = s.clip.as_deref() else {
                        return;
                    };
                    let preset = match rosmo::view::View::capture(clip, &s.edit, s.frame) {
                        Ok(v) => v,
                        Err(err) => {
                            s.status = err.to_string();
                            return;
                        }
                    };
                    tx.save_file(
                        FileDialogOptions {
                            title: "Save gyro view".into(),
                            file_name: Some("My view.rosmoview".into()),
                            filters: vec![("Rosmo view".into(), vec!["rosmoview".into()])],
                            ..Default::default()
                        },
                        move |s: &mut State, result, _| match result {
                            Ok(Some(mut path)) => {
                                path.set_extension("rosmoview");
                                s.status = match preset.save(&path) {
                                    Ok(()) => "Saved gyro view".into(),
                                    Err(e) => format!("View not saved · {e}"),
                                }
                            }
                            Err(err) => s.status = err.to_string(),
                            _ => {}
                        },
                    )
                }),
        );
    let mut panel = col().gap(6.);
    if s.edit.keys.is_empty() && s.edit.tracking.is_none() {
        bar = bar
            .child(load_file(
                "view-angle",
                "Angle",
                "rosmoview",
                State::load_angle,
            ))
            .child(load_file(
                "view-path",
                "Path",
                "rosmoview",
                State::load_path,
            ));
        panel = panel.child(bar).child(label(
            "Load one angle or fit saved keys to this trim.",
            11.,
            450.,
            DIM,
        ));
    } else {
        panel = panel.child(bar);
    }
    if s.edit.tracking.is_none() {
        panel = panel.child(
            row()
                .center_y()
                .gap(7.)
                .child(btn("fix-view", "Fix here", State::fix_view))
                .child(label("Return to view after 2 s", 11., 450., DIM)),
        );
    }
    panel
}

fn moves(index: Option<usize>) -> El {
    let mut panel = col().gap(6.);
    for pair in rosmo::sequence::CameraMove::GRID {
        let mut r = row().gap(6.);
        for (name, kind) in pair {
            r = r.child(
                btn(&format!("move-{name}"), name, move |s| {
                    if let Some(index) = index {
                        s.studio
                            .change(rosmo::sequence::Change::CameraMove { index, kind });
                    } else {
                        s.camera_move(kind)
                    }
                })
                .w((TRACK - 6.) / 2.),
            );
        }
        panel = panel.child(r);
    }
    panel
}
fn follow_axes(at: usize, mode: rosmo::track::FollowMode, index: Option<usize>) -> El {
    let mut r = row().gap(6.);
    for (name, axis) in ["Both", "Pan only", "Tilt only"]
        .into_iter()
        .zip(rosmo::track::FollowMode::ALL)
    {
        let on = mode == axis;
        r = r.child(
            base(&format!("axis-{name}"), name)
                .w((TRACK - 12.) / 3.)
                .fill(c(if on { BLUE } else { FAINT }))
                .hover(c(if on { 0x99ccff } else { LINE }))
                .child(label(name, 12., 550., if on { INK } else { LIGHT }))
                .on_press(move |s: &mut State| {
                    if let Some(index) = index {
                        s.studio.change(rosmo::sequence::Change::Follow {
                            index,
                            settings: rosmo::project::Follow {
                                at: Some(at),
                                mode: Some(axis),
                                ..Default::default()
                            },
                        });
                    } else {
                        s.change(|e| {
                            if let Some(i) = e.nearest(at)
                                && let Some(t) = e.subject_mut(i)
                            {
                                t.mode = axis;
                            }
                        });
                    }
                }),
        );
    }
    r
}
fn reframe(s: &State) -> El {
    if s.key_panel.open && s.edit.format != 3 {
        return keys::panel(s);
    }
    if s.fx_open && s.edit.format != 3 {
        return fx::panel(s);
    }
    let f = s.frame;
    let keyed = s.edit.keys.iter().any(|k| k.0 == f);
    let mut p = col()
        .gap(10.)
        .child(heading("Aspect ratio"))
        .child(segment(
            "ratio",
            ["16:9", "9:16", "1:1", "360°"],
            s.edit.format,
            |s, i| {
                s.armed = false;
                s.selection = None;
                s.magnification = 1.;
                if i == 1 && s.edit.format != 1 {
                    s.social(1)
                } else {
                    s.change(|e| e.format = i)
                }
            },
        ))
        .child(line())
        .child(
            row()
                .center_y()
                .gap(5.)
                .child(heading("Vertical"))
                .child(spacer())
                .child(btn("tiktok", "TikTok", |s| s.social(1)))
                .child(btn("reels", "Reels", |s| s.social(2))),
        );
    if s.edit.format != 3 {
        p = p
            .child(fx::button(s.edit.effects.len()))
            .child(keys::button());
        if !s.edit.tracking_at(f) {
            p = connection::panel(s, p, None, &s.edit, f, 0..s.frames());
        }
    }
    if s.edit.format == 1 {
        p = p
            .child(heading("Safe area guides"))
            .child(segment(
                "guide",
                ["Off", "TikTok", "Reels"],
                s.guides,
                |s, i| s.guides = i,
            ))
            .child(label("Approximate · Preview only", 11., 450., DIM));
    }
    if s.edit.format != 3 && s.clip.as_ref().is_some_and(|c| c.rig.projection <= 0.) {
        let mut lens = row()
            .center_y()
            .gap(4.)
            .child(heading("Lens"))
            .child(spacer());
        if s.edit.keys.is_empty() && s.edit.tracking.is_none() {
            lens = lens.child(btn("pov", "Rider POV", |s| {
                s.apply_pov(rosmo::edit::Edit::pov)
            }));
            if s.clip.as_ref().is_some_and(|c| c.rig.has_gyro()) {
                lens = lens.child(btn("smooth-pov", "Smooth POV", |s| {
                    s.apply_pov(rosmo::edit::Edit::smooth_pov)
                }));
            }
        }
        p = p.child(line()).child(lens);
        if s.edit.keys.is_empty()
            && s.edit.tracking.is_none()
            && s.clip.as_ref().is_some_and(|c| c.rig.projection == 0.)
        {
            p = p.child(
                row()
                    .center_y()
                    .child(label("Follow a dark board on snow", 11., 450., DIM))
                    .child(spacer())
                    .child(btn("board", "Auto tilt", |s| s.follow_board())),
            );
        }
        p = p.child(slider(s, "FPV bank", 34, 0., 100.));
        p = p.child(slider(s, "Wide-angle curvature", 32, 0., 100.));
        if s.edit.format == 0 && s.edit.curvature > 0. {
            p = p.child(segment(
                "lens-shape",
                ["Standard", "Action wide"],
                s.edit.action_lens as u8,
                |s, i| s.change(|e| e.action_lens = i == 1),
            ));
        }
    }
    if s.edit.format != 3 && s.clip.as_ref().is_some_and(|c| c.rig.has_gyro()) {
        p = p.child(line()).child(view_controls(s));
    }
    if s.clip.as_ref().is_some_and(|c| c.rig.projection == 0.) {
        p = stabilization_controls(p, &s.edit, None);
    } else {
        p = p.child(label(
            if s.clip.as_ref().is_some_and(|c| c.rig.projection < 0.) {
                "Stitched 360° source"
            } else {
                "Flat video · 100° source view"
            },
            12.,
            500.,
            DIM,
        ));
    }
    if s.edit.format != 3
        && s.edit.tracking.is_none()
        && s.edit.end > s.edit.start + 1
        && s.edit.keys.is_empty()
    {
        p = p.child(line()).child(
            row()
                .center_y()
                .child(heading("Camera moves"))
                .child(spacer())
                .child(btn(
                    "camera-moves",
                    if s.moves_open { "Hide" } else { "Browse 12" },
                    |s| s.moves_open = !s.moves_open,
                )),
        );
        if s.moves_open {
            p = p.child(moves(None)).child(label(
                "Applies to trim · Editable keys",
                11.,
                450.,
                DIM,
            ));
        }
    }
    p = p.child(line()).child(
        row()
            .center_y()
            .child(heading("Tracking"))
            .child(spacer())
            .child(load_file(
                "read-track",
                "Load track",
                "rosmotrack",
                State::import_track,
            )),
    );
    if let Some(m) = &s.model {
        p = p.child(
            row()
                .center_y()
                .gap(4.)
                .child(label(
                    m.name.chars().take(13).collect::<String>(),
                    12.,
                    500.,
                    BLUE,
                ))
                .child(spacer())
                .child(btn(
                    "assist",
                    if s.assisted { "AI on" } else { "AI off" },
                    |s| s.assisted = !s.assisted,
                ))
                .child(btn(
                    "uninstall",
                    "Remove",
                    |s| match crate::extensions::Model::remove() {
                        Ok(()) => {
                            s.model = None;
                            s.status = "Removed local model".into()
                        }
                        Err(e) => s.status = e.to_string(),
                    },
                )),
        )
    } else {
        p = p.child(load_file(
            "install",
            "Install AI extension",
            "rosmoext",
            |s, path| {
                s.model = Some(crate::extensions::Model::install(path)?);
                s.assisted = true;
                Ok(())
            },
        ))
    }
    if s.armed {
        p = p
            .child(line())
            .child(heading(s.track_tool.name()))
            .child(label("Drag a box around the subject.", 12., 500., BLUE))
            .child(label(
                match s.track_tool {
                    crate::track::Tool::Replace if !s.edit.more_tracks.is_empty() => {
                        "Replace this subject section"
                    }
                    crate::track::Tool::Replace => "Track both ways to the trim",
                    crate::track::Tool::Add(..) => "Track inside the open section",
                    crate::track::Tool::Recover => "Follow through the missing section",
                    crate::track::Tool::Pin(_) => "Blend this correction into nearby frames",
                    crate::track::Tool::Retrack(_) => "Track only inside the chosen radius",
                },
                12.,
                450.,
                DIM,
            ))
            .child(repair::search_buttons(s))
            .child(btn("disarm", "Cancel selection", State::arm))
    } else if let Some(t) = s.edit.nearby(f) {
        let selected = s.edit.nearest(f).unwrap();
        let fps = s.fps() as f64;
        if t.estimated(f) {
            p = p.child(label("Estimated path · check subject", 12., 550., 0xffbf75))
        }
        p = p.child(repair::panel(s, None, t));
        p = p
            .child(line())
            .child(
                row()
                    .center_y()
                    .child(heading("Subject tracking"))
                    .child(spacer())
                    .child(mono(
                        format!("{:.1} s", (t.end - t.start) as f64 / fps),
                        12.,
                        BLUE,
                    )),
            )
            .child(mono(
                format!(
                    "{}  –  {}",
                    timestamp(t.start, fps),
                    timestamp(t.end - 1, fps)
                ),
                11.,
                DIM,
            ))
            .child(
                row()
                    .gap(6.)
                    .child(btn("track-in", "Start here", |s| {
                        s.trim_track(true, s.frame)
                    }))
                    .child(btn("track-out", "End here", |s| {
                        s.trim_track(false, s.frame)
                    }))
                    .child(tool(
                        "reset-track",
                        "Restore full tracking range",
                        &RESET,
                        move |s| {
                            s.change(|e| {
                                if let Some(r) = e.handles(selected)
                                    && let Some(t) = e.subject_mut(selected)
                                {
                                    t.start = r.start;
                                    t.end = r.end;
                                }
                            })
                        },
                    )),
            )
            .child(follow_axes(t.start, t.mode, None))
            .child(slider(s, "Camera smoothing", 24, 0., 100.))
            .child(slider(s, "Ease into and out of track", 33, 0., 5.))
            .child(
                row()
                    .gap(6.)
                    .child(btn(
                        "box",
                        if s.show_box { "Hide box" } else { "Show box" },
                        |s| s.show_box = !s.show_box,
                    ))
                    .child(btn(
                        "bake",
                        if selected != 0 || !s.edit.more_tracks.is_empty() {
                            "All to keys"
                        } else {
                            "To keys"
                        },
                        |s| {
                            s.change(Edit::bake_track);
                            s.status = "Converted subject track to camera keys".into()
                        },
                    ))
                    .child(btn("clear-track", "Remove", move |s| {
                        s.change(|e| e.remove_subject(selected));
                        s.status.clear()
                    })),
            );
    }
    p = p.child(line()).child(
        row()
            .center_y()
            .child(heading("Camera"))
            .child(spacer())
            .child(tool("resetcam", "Reset camera", &RESET, |s| {
                let f = s.frame;
                s.change(|e| {
                    let mut cam = Edit::new(1).camera;
                    if e.tracking_at(f) {
                        e.subject_mut(e.nearest(f).unwrap()).unwrap().offset = [0.; 2];
                        cam[..2].copy_from_slice(&e.at(f)[..2]);
                    }
                    e.set_camera(f, cam, false)
                })
            })),
    );
    for (i, (name, min, max)) in [
        ("Pan", -180., 180.),
        ("Tilt", -90., 90.),
        ("Roll", -180., 180.),
        ("Field of view", 35., 175.),
    ]
    .into_iter()
    .enumerate()
    {
        if i != 3 || s.edit.format != 3 {
            p = p.child(slider(s, name, i, min, max))
        }
    }
    p.child(line())
        .child(heading("Default keyframe easing"))
        .child(segment(
            "ease",
            ["Smooth", "Linear", "In", "Out", "Hold"],
            s.edit.easing,
            |s, i| s.change(|e| e.easing = i),
        ))
        .child(heading("Camera motion blur"))
        .child(segment(
            "blur",
            ["Off", "90°", "180°", "360°"],
            s.edit.blur,
            |s, i| s.change(|e| e.blur = i),
        ))
        .child(
            row()
                .center_y()
                .child(heading("Keyframes"))
                .child(spacer())
                .child(mono(s.edit.keys.len().to_string(), 12., DIM)),
        )
        .child(
            row()
                .gap(6.)
                .child(tool("prev-key", "Previous keyframe", &BACK, |s| {
                    if let Some(&(f, _)) = s.edit.keys.iter().rev().find(|k| k.0 < s.frame) {
                        s.seek(f)
                    }
                }))
                .child(
                    base("key", "Toggle keyframe")
                        .grow(1.)
                        .fill(c(FAINT))
                        .child(icon(&KEY, 15.).color(c(MINT)))
                        .child(label(
                            if keyed {
                                "Remove keyframe"
                            } else {
                                "Add keyframe"
                            },
                            12.,
                            550.,
                            LIGHT,
                        ))
                        .on_press(State::keyframe),
                )
                .child(tool("next-key", "Next keyframe", &NEXT, |s| {
                    if let Some(&(f, _)) = s.edit.keys.iter().find(|k| k.0 > s.frame) {
                        s.seek(f)
                    }
                })),
        )
        .child(line())
        .child(heading("Project file"))
        .child(
            row()
                .gap(8.)
                .child(load_file(
                    "open-project",
                    "Load edit",
                    "rosmo",
                    State::load_project,
                ))
                .child(
                    base("save-project", "Save a copy for CLI editing")
                        .px(9.)
                        .fill(c(FAINT))
                        .child(label("Save copy…", 12., 550., MINT))
                        .on_press(|s: &mut State, tx: &mut Tx| {
                            let Some(c) = &s.clip else { return };
                            let result = rosmo::project::Project::from_clip(c, s.edit.clone());
                            tx.save_file(
                                FileDialogOptions {
                                    title: "Save project copy".into(),
                                    file_name: Some("Project.rosmo".into()),
                                    ..Default::default()
                                },
                                move |s: &mut State, file, _| match file {
                                    Ok(Some(mut path)) => {
                                        path.set_extension("rosmo");
                                        s.status = match result.and_then(|doc| {
                                            rosmo::project::write(&path, &doc, false)
                                        }) {
                                            Ok(()) => "Project copy saved".into(),
                                            Err(err) => err.to_string(),
                                        }
                                    }
                                    Err(err) => s.status = err.to_string(),
                                    _ => {}
                                },
                            )
                        }),
                ),
        )
}

fn color(s: &State) -> El {
    let mut p = col()
        .gap(7.)
        .child(
            row()
                .center_y()
                .gap(5.)
                .child(heading("Presets"))
                .child(spacer())
                .child(load_file(
                    "load-look",
                    "Load",
                    "rosmolook",
                    State::load_look,
                ))
                .child(
                    base("save-look", "Save color preset")
                        .px(9.)
                        .fill(c(FAINT))
                        .child(label("Save as…", 12., 550., MINT))
                        .on_press(|s: &mut State, tx: &mut Tx| {
                            let e = s.edit.clone();
                            tx.save_file(
                                FileDialogOptions {
                                    title: "Save LUT and color settings".into(),
                                    file_name: Some("My look.rosmolook".into()),
                                    filters: vec![(
                                        "Rosmo preset".into(),
                                        vec!["rosmolook".into()],
                                    )],
                                    ..Default::default()
                                },
                                move |s: &mut State, result, _| match result {
                                    Ok(Some(mut path)) => {
                                        path.set_extension("rosmolook");
                                        s.status = match crate::extensions::save_look(&path, &e) {
                                            Ok(()) => "Saved color preset".into(),
                                            Err(err) => format!("Preset not saved · {err}"),
                                        }
                                    }
                                    Err(err) => s.status = err.to_string(),
                                    _ => {}
                                },
                            )
                        }),
                ),
        )
        .child(line())
        .child(heading("Color profile"))
        .child(segment(
            "profile",
            ["Neutral", "Alpine", "Film", "Mono"],
            s.edit.color.profile,
            |s, i| {
                s.change(|e| {
                    e.color.profile = i;
                    if e.color.mix == 0. {
                        e.color.mix = 100.
                    }
                })
            },
        ))
        .child(slider(s, "Profile amount", 25, 0., 100.))
        .child(heading("RGB histogram"))
        .child(el().size(TRACK, 62.).pixels(&s.histogram).radius(4.))
        .child(
            row()
                .center_y()
                .child(heading("Input LUT"))
                .child(spacer())
                .child(
                    base("choose-lut", "Open LUT")
                        .px(8.)
                        .child(label("Load .cube", 12., 550., MINT))
                        .on_press(|_: &mut State, tx: &mut Tx| {
                            tx.open_file(
                                FileDialogOptions {
                                    title: "Open 3D LUT".into(),
                                    filters: vec![("Cube".into(), vec!["cube".into()])],
                                    ..Default::default()
                                },
                                |s: &mut State, result, _| match result {
                                    Ok(Some(p)) => s.load_lut(Some(p)),
                                    Err(e) => s.status = e.to_string(),
                                    _ => {}
                                },
                            );
                        }),
                ),
        );
    if let Some(path) = &s.edit.lut {
        p = p.child(
            row()
                .center_y()
                .child(label(
                    if path == Path::new(DJI_LUT) {
                        "D-Log M  →  Rec.709".to_string()
                    } else {
                        path.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .chars()
                            .take(23)
                            .collect::<String>()
                    },
                    12.,
                    500.,
                    MINT,
                ))
                .child(spacer())
                .child(btn("clear-lut", "Off", |s| s.load_lut(None))),
        );
    } else if Path::new(DJI_LUT).exists() {
        p = p.child(btn("dji-lut", "DJI D-Log M  →  Rec.709", |s| {
            s.load_lut(Some(DJI_LUT.into()))
        }))
    } else {
        p = p.child(label("No LUT applied", 12., 450., DIM))
    }
    if s.edit.lut.is_some() {
        p = p.child(slider(s, "LUT strength", 16, 0., 100.))
    }
    p = p.child(heading("Transfer after LUT")).child(segment(
        "transfer",
        ["Legacy", "Rec.709", "sRGB"],
        s.edit.color.input,
        |s, i| s.change(|e| e.color.input = i),
    ));
    p = p.child(line()).child(
        row()
            .center_y()
            .child(heading("Light & color"))
            .child(spacer())
            .child(tool("resetgrade", "Reset grade", &RESET, |s| {
                s.change(|e| {
                    e.grade = [0.; 7];
                    e.tone = [0.; 5];
                    e.color = rosmo::color::Color::neutral(e.color.input);
                    e.lut_strength = 100.
                })
            })),
    );
    for (i, name) in [
        "Exposure",
        "Contrast",
        "Saturation",
        "Temperature",
        "Tint",
        "Shadows",
        "Highlights",
        "Blacks",
        "Whites",
        "Gamma",
        "Vibrance",
        "Hue",
    ]
    .iter()
    .enumerate()
    {
        let max = match i {
            0 => 3.,
            11 => 180.,
            _ => 100.,
        };
        p = p.child(slider(s, name, i + 4, -max, max))
    }
    p.child(line())
        .child(heading("Tonal balance"))
        .child(slider(s, "Highlight roll-off", 26, 0., 100.))
        .child(slider(s, "Shadow warmth", 27, -100., 100.))
        .child(slider(s, "Highlight warmth", 28, -100., 100.))
        .child(line())
        .child(heading("Color mixer"))
        .child(segment(
            "band",
            ["R", "Y", "G", "C", "B", "M"],
            s.band as u8,
            |s, i| s.band = i as usize,
        ))
        .child(label(
            ["Red", "Yellow", "Green", "Cyan", "Blue", "Magenta"][s.band],
            12.,
            550.,
            [0xff8080, 0xffdf80, 0x80ec96, 0x80eeee, 0x80adff, 0xff92d7][s.band],
        ))
        .child(slider(s, "Hue shift", 29, -60., 60.))
        .child(slider(s, "Saturation", 30, -100., 100.))
        .child(slider(s, "Luminance", 31, -100., 100.))
}

fn audio(s: &State) -> El {
    let m = &s.edit.sound;
    let mut p = col()
        .gap(9.)
        .child(heading("Camera audio"))
        .child(segment(
            "cam_audio",
            ["Off", "On"],
            s.edit.audio as u8,
            |s, i| {
                s.begin();
                s.edit.audio = i == 1;
                s.audio_changed()
            },
        ))
        .child(slider(s, "Camera level", 17, 0., 150.))
        .child(line())
        .child(heading("Music"))
        .child(btn_music(m.track.is_some()));
    if let Some(path) = &m.track {
        p = p.child(
            row()
                .center_y()
                .child(label(
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .chars()
                        .take(22)
                        .collect::<String>(),
                    12.,
                    500.,
                    MINT,
                ))
                .child(spacer())
                .child(btn("remove_music", "Remove", |s| {
                    s.begin();
                    s.edit.sound.track = None;
                    s.audio_changed()
                })),
        );
        let len = s.music_len.max(m.offset + m.duration).max(0.02);
        p = p
            .child(slider(s, "Music level", 18, 0., 150.))
            .child(slider(
                s,
                "Timeline start",
                19,
                0.,
                (s.frames() - 1).max(1) as f32 / s.fps(),
            ))
            .child(slider(s, "Trim from start", 20, 0., len - 0.01))
            .child(slider(s, "Duration", 21, 0.001, (len - m.offset).max(0.01)))
            .child(slider(s, "Fade in", 22, 0., m.duration.clamp(0.001, 30.)))
            .child(slider(s, "Fade out", 23, 0., m.duration.clamp(0.001, 30.)));
    } else {
        p = p.child(label("Music starts at the playhead.", 12., 450., DIM))
    }
    p
}
fn btn_music(replace: bool) -> El {
    primary(
        "music",
        if replace {
            "Replace music…"
        } else {
            "Add music…"
        },
    )
    .on_press(|_: &mut State, tx: &mut Tx| {
        tx.open_file(
            FileDialogOptions {
                title: "Choose music".into(),
                filters: vec![(
                    "Audio".into(),
                    [
                        "mp3", "m4a", "aac", "ogg", "flac", "wav", "opus", "aiff", "mp4", "mov",
                    ]
                    .map(String::from)
                    .to_vec(),
                )],
                ..Default::default()
            },
            |s: &mut State, result, _| match result {
                Ok(Some(path)) => {
                    if s.studio.active {
                        s.studio.music(path)
                    } else {
                        s.music(path)
                    }
                }
                Err(e) => s.status = e.to_string(),
                _ => {}
            },
        );
    })
}

fn delivery(s: &State) -> El {
    let e = &s.edit;
    let (w, h) = e.dimensions(false);
    let clip = s.clip.as_ref().unwrap();
    let mut sizes = vec![];
    for size in [0, 1, 3, 2] {
        let mut edit = e.clone();
        edit.size = size;
        let (w, h) = edit.dimensions(false);
        sizes.push(format!("{}p", w.min(h)))
    }
    col()
        .gap(11.)
        .child(heading("Export video"))
        .child(label("Resolution", 12., 500., DIM))
        .child(segment(
            "res",
            [&sizes[0], &sizes[1], &sizes[2], &sizes[3]],
            [0, 1, 3, 2][e.size as usize],
            |s, i| s.change(|e| e.size = [0, 1, 3, 2][i as usize]),
        ))
        .child(label("Quality", 12., 500., DIM))
        .child(segment(
            "quality",
            ["Draft", "Balanced", "Master"],
            e.quality,
            |s, i| s.change(|e| e.quality = i),
        ))
        .child(label("Video codec", 12., 500., DIM))
        .child(segment(
            "codec",
            ["H.264", "HEVC 10-bit"],
            e.hevc as u8,
            |s, i| s.change(|e| e.hevc = i == 1),
        ))
        .child(label("Encoder", 12., 500., DIM))
        .child(segment(
            "encoder",
            [
                "Software",
                if cfg!(target_os = "macos") {
                    "VideoToolbox"
                } else {
                    "NVENC"
                },
            ],
            e.hardware as u8,
            |s, i| s.change(|e| e.hardware = i == 1),
        ))
        .child(label("Camera audio", 12., 500., DIM))
        .child(segment("audio", ["Off", "On"], e.audio as u8, |s, i| {
            s.begin();
            s.edit.audio = i == 1;
            s.audio_changed()
        }))
        .child(line())
        .child(label(
            if e.sound.track.is_some() {
                "Music track in mix"
            } else {
                "No music track"
            },
            12.,
            450.,
            DIM,
        ))
        .child(heading(if e.format == 3 {
            "Equirectangular 360°"
        } else {
            "Reframed video"
        }))
        .child(mono(format!("{w} × {h}  ·  {:.2} fps", clip.fps), 12., DIM))
        .child(mono(
            format!("MP4  ·  {:.2} seconds", clip.seconds(e.end - e.start)),
            12.,
            DIM,
        ))
        .child(label(
            format!(
                "Save in {}",
                s.project
                    .as_deref()
                    .map(|p| project_title(p, 25))
                    .unwrap_or_default()
            ),
            12.,
            500.,
            MINT,
        ))
        .child(if s.job.is_none() {
            primary("render", "Export MP4")
                .on_press(|s: &mut State, tx: &mut Tx| export_dialog(s, tx, false))
        } else {
            label("Processing…", 12., 500., MINT)
        })
}

fn inspector(s: &State, h: f32) -> El {
    let mut tabs = row().gap(4.).h(52.).px(PAD).center_y();
    for (i, name) in [(0, "Frame"), (1, "Color"), (3, "Audio"), (2, "Export")] {
        let on = s.tab == i;
        let fg = c(if on { MINT } else { DIM });
        tabs = tabs.child(
            base(&format!("tab{i}"), name)
                .w((TRACK - 12.) / 4.)
                .fill(c(if on { LINE } else { PANEL }))
                .child(label(name, 12., 550., LIGHT).color(fg))
                .on_press(move |s: &mut State| s.tab = i),
        )
    }
    let content = if s.clip.is_none() {
        label("No clip selected", 13., 500., DIM)
    } else {
        match s.tab {
            0 => reframe(s),
            1 => color(s),
            3 => audio(s),
            _ => delivery(s),
        }
    };
    col()
        .size(RIGHT, h)
        .fill(c(PANEL))
        .child(tabs)
        .child(line())
        .child(
            col()
                .key(format!("inspector{}-{}", s.tab, s.fx_open))
                .w(RIGHT)
                .h(h - 53.)
                .px(PAD)
                .py(15.)
                .scroll(ScrollSpec::default())
                .child(content),
        )
}

fn monitor(s: &State, w: f32, h: f32) -> El {
    let Some(clip) = &s.clip else {
        return col()
            .size(w, h)
            .gap(16.)
            .center()
            .child(icon(&LOGO, 48.).color(c(MINT)))
            .child(heading(if s.selected.is_some() || !s.status.is_empty() {
                &s.status
            } else {
                "Drop footage here to add it to this project"
            }))
            .child(
                base("browse", "Browse files")
                    .px(16.)
                    .fill(c(FAINT))
                    .child(label("Choose videos", 13., 500., MINT))
                    .on_press(choose),
            );
    };
    let (pw, ph) = s.edit.dimensions(true);
    let scale = ((w - 28.) / pw as f32).min((h - 88.) / ph as f32);
    let mag = if s.edit.format == 3 {
        s.magnification
    } else {
        1.
    };
    let (vw, vh) = (scale * pw as f32, scale * ph as f32);
    let viewer = if s.ready {
        let mut viewer = el()
            .key("viewer")
            .size(scale * pw as f32, scale * ph as f32)
            .clip_rounded(1.)
            .child(
                el().size(vw * mag, vh * mag)
                    .absolute(vw * (1. - mag) / 2., vh * (1. - mag) / 2.)
                    .pixels_fit(&s.monitor, SurfaceFit::Fit),
            )
            .pointer_buttons([rune::PointerButton::Secondary])
            .on_secondary_press_local(|s: &mut State, ev, _| {
                if !s.armed {
                    s.menu = Some((ev.window_x, ev.window_y, s.frame))
                }
            })
            .on_press(|s: &mut State| {
                if !s.armed {
                    s.toggle()
                }
            })
            .on_wheel(|s: &mut State, ev, tx| {
                if !ev.cancelled {
                    repair::zoom(s, ev.ticks.map_or(ev.dy * 0.0025, |n| n * 0.075))
                }
                tx.instant();
                true
            })
            .on_magnify(|s: &mut State, ev, tx| {
                repair::zoom(s, ev.delta);
                tx.instant();
                true
            })
            .cursor(if s.armed {
                Cursor::Pointer
            } else {
                Cursor::Grab
            })
            .on_drag(move |s: &mut State, d: &mut Drag, tx| {
                if repair::look_drag(s, d, tx.button()) {
                    return;
                }
                let point = || {
                    glam::Vec2::splat(0.5)
                        + (glam::Vec2::new(d.x / d.w, d.y / d.h) - glam::Vec2::splat(0.5)) / mag
                };
                if matches!(d.phase, Phase::Down)
                    && s.armed
                    && tx.button() == rune::PointerButton::Primary
                {
                    d.data = -1.;
                    d.data_xy = point().to_array();
                }
                if d.data < 0. {
                    if !s.armed || d.cancelled || d.escaped {
                        s.selection = None;
                        return;
                    }
                    let bounds = crate::track::rect(glam::Vec2::from_array(d.data_xy), point());
                    s.selection = Some(bounds);
                    if matches!(d.phase, Phase::Up) {
                        if (bounds[2] - bounds[0]) * d.w * mag < 6.
                            || (bounds[3] - bounds[1]) * d.h * mag < 6.
                        {
                            s.selection = None;
                            s.status = "Drag a larger box around the subject".into();
                        } else {
                            s.track(bounds)
                        }
                    }
                    return;
                }
                if matches!(d.phase, Phase::Down) {
                    d.data_rect = s.edit.at(s.frame);
                    return;
                }
                if d.cancelled || d.escaped {
                    s.live = None;
                    s.refresh();
                    return;
                }
                if d.data < 0. || (d.data == 0. && d.dx.hypot(d.dy) <= 4.) {
                    return;
                }
                if d.data == 0. {
                    s.begin();
                    d.data = 1.
                }
                let mut cam = d.data_rect;
                let angle = if s.edit.format == 3 {
                    360. / mag
                } else {
                    cam[3]
                };
                cam[0] = wrap(cam[0] - d.dx * angle / d.w);
                cam[1] = (cam[1] + d.dy * angle / d.w).clamp(-90., 90.);
                s.camera_drag(cam, matches!(d.phase, Phase::Up))
            });
        let bounds = if s.armed {
            s.selection
        } else if s.show_box && s.fx_hover.is_none() {
            s.edit.subject_at(s.frame).and_then(|t| {
                t.overlay_at(
                    &s.edit,
                    s.frame,
                    s.edit.framed(&s.clip.as_ref()?.rig, s.frame),
                )
            })
        } else {
            None
        };
        if let Some([l, t, r, b]) = bounds {
            let (x, y, w, h) = (
                ((l - 0.5) * mag + 0.5) * vw,
                ((t - 0.5) * mag + 0.5) * vh,
                (r - l) * vw * mag,
                (b - t) * vh * mag,
            );
            if w > 2. && h > 2. {
                let mut outline = el()
                    .size(w, h)
                    .absolute(x, y)
                    .border(2., c(BLUE))
                    .radius(4.)
                    .fill(c(BLUE).alpha(if s.armed { 0.13 } else { 0.035 }));
                for (u, v) in [(0., 0.), (w, 0.), (0., h), (w, h)] {
                    outline = outline.child(
                        el().size(7., 7.)
                            .absolute(u - 3.5, v - 3.5)
                            .fill(c(LIGHT))
                            .border(1., c(BLUE))
                            .radius(2.),
                    )
                }
                viewer = viewer.child(outline)
            }
        }
        if s.edit.format == 1 && s.guides != 0 {
            let [l, t, r, b] = if s.guides == 1 {
                [0.07, 0.105, 0.82, 0.76]
            } else {
                [0.07, 0.14, 0.85, 0.79]
            };
            let mask = |x, y, w, h| el().absolute(x, y).size(w, h).fill(c(0x05080d).alpha(0.25));
            viewer = viewer
                .child(mask(0., 0., vw, t * vh))
                .child(mask(0., vh * b, vw, vh * (1. - b)))
                .child(mask(0., t * vh, l * vw, (b - t) * vh))
                .child(mask(r * vw, t * vh, (1. - r) * vw, (b - t) * vh))
                .child(
                    el().absolute(l * vw, t * vh)
                        .size((r - l) * vw, (b - t) * vh)
                        .border(1., c(LIGHT).alpha(0.67))
                        .radius(4.),
                );
        }
        viewer
    } else {
        label("Decoding preview…", 13., 450., DIM)
    };
    let (mw, mh) = s.rendered.unwrap_or_else(|| s.edit.monitor(false, s.proxy));
    let mut top = row()
        .h(44.)
        .center_y()
        .px(14.)
        .gap(6.)
        .child(mono(format!("{mw} × {mh}"), 11., MINT))
        .child(btn(
            "source",
            if s.proxy { "Proxy" } else { "Source" },
            |s| {
                s.proxy = !s.proxy;
                s.detail_frame = None;
                s.refresh()
            },
        ))
        .child(
            base("hq", "Refine paused pictures at 4K")
                .h(24.)
                .px(8.)
                .fill(c(if s.hq { MINT } else { FAINT }))
                .child(label("Auto 4K", 11., 650., if s.hq { INK } else { DIM }))
                .on_press(|s: &mut State| {
                    s.hq = !s.hq;
                    s.refresh()
                }),
        );
    if s.edit.format == 1 {
        top = top.child(btn(
            "focus",
            if s.focus {
                "Full timeline"
            } else {
                "Tall view"
            },
            |s| s.focus = !s.focus,
        ))
    }
    top = top.child(spacer());
    if w > 620. {
        top = top.child(mono(
            format!("{}   /   {:.2} fps", crate::gpu::label(), clip.fps),
            11.,
            DIM,
        ))
    }
    let top = if mag > 1. {
        top.child(label(format!("{mag:.1}×"), 11., 550., MINT))
    } else {
        top
    };
    let footer = row()
        .h(44.)
        .center_y()
        .px(14.)
        .gap(8.)
        .child(icon(&FRAME, 15.).color(c(DIM)))
        .child({
            base("track", "Drag a box around the subject")
                .px(8.)
                .fill(c(if s.armed { MINT } else { FAINT }))
                .child(label(
                    if s.armed {
                        "Drag a box · Cancel"
                    } else if s.edit.tracking.is_some() && !s.edit.tracking_at(s.frame) {
                        "Add subject"
                    } else if s.edit.tracking_at(s.frame) {
                        "Replace track"
                    } else {
                        "Track subject"
                    },
                    12.,
                    550.,
                    if s.armed { INK } else { LIGHT },
                ))
                .on_press(|s: &mut State| s.arm())
        })
        .child(spacer())
        .child(
            base("compare", "Bypass grade")
                .px(9.)
                .fill(c(if s.before { LINE } else { BG }))
                .child(icon(&COMPARE, 15.).color(c(if s.before { MINT } else { DIM })))
                .child(label(
                    if s.before {
                        "Original color"
                    } else {
                        "Compare"
                    },
                    12.,
                    500.,
                    if s.before { MINT } else { DIM },
                ))
                .on_press(|s: &mut State| {
                    s.before = !s.before;
                    s.refresh()
                }),
        );
    col()
        .size(w, h)
        .fill(c(BG))
        .child(top)
        .child(col().size(w, h - 88.).center().child(viewer))
        .child(footer)
}

fn timestamp(frame: usize, fps: f64) -> String {
    let base = fps.round().max(1.) as usize;
    let t = frame / base;
    format!(
        "{:02}:{:02}:{:02}:{:02}",
        t / 3600,
        t / 60 % 60,
        t % 60,
        frame % base
    )
}
fn track_height(s: &State) -> f32 {
    if s.edit.tracking.is_some() { 25. } else { 0. }
}
fn timeline(s: &State, w: f32) -> El {
    let Some(clip) = &s.clip else {
        return col().size(w, 222.).center().fill(c(PANEL)).child(label(
            "Import footage to begin",
            13.,
            500.,
            DIM,
        ));
    };
    let fps = clip.fps;
    let e = &s.edit;
    let frames = s.frames();
    let playing = s.playing.is_some();
    let controls = row()
        .size(w, 52.)
        .px(20.)
        .center_y()
        .gap(6.)
        .child(mono(timestamp(s.frame, fps), 14., MINT))
        .child(mono(format!("/  {}", timestamp(frames, fps)), 12., DIM))
        .child(spacer())
        .child(tool(
            "sound",
            "Toggle monitor audio",
            if s.muted { &MUTE } else { &SOUND },
            State::mute,
        ))
        .child(tool("back", "Previous frame", &BACK, |s| {
            s.seek(s.frame.saturating_sub(1))
        }))
        .child(
            base("play", "Play or pause")
                .size(36., 36.)
                .radius(18.)
                .fill(c(MINT))
                .hover(c(0xa2ffe6))
                .child(icon(if playing { &PAUSE } else { &PLAY }, 18.).color(c(INK)))
                .on_press(State::toggle),
        )
        .child(tool("forward", "Next frame", &NEXT, |s| {
            s.seek(s.frame + 1)
        }))
        .child(markers::button(s))
        .child(tool("add-key", "Toggle keyframe", &KEY, State::keyframe))
        .child(spacer())
        .child(btn("zoom_out", "−", |s| s.scale_time(false)))
        .child(mono(format!("{}×", s.zoom), 11., DIM))
        .child(btn("zoom_in", "+", |s| s.scale_time(true)))
        .child(btn("mark-in", "Set in", |s| s.trim(true)))
        .child(btn("mark-out", "Set out", |s| s.trim(false)))
        .child(tool("resettrim", "Reset trim", &RESET, |s| {
            let n = s.frames();
            s.change(|e| {
                e.start = 0;
                e.end = n
            })
        }));
    let width = w - 40.;
    let extra = track_height(s);
    let span = s.span();
    let left = s.left;
    let right = left + span;
    let at = |f: usize| (f as f32 - left as f32) * width / span as f32;
    if e.format == 1 && s.focus {
        let start = at(e.start).clamp(0., width);
        let end = at(e.end).clamp(0., width);
        let mut strip = el()
            .size(width, 27.)
            .key("compact-scrub")
            .cursor(Cursor::Pointer)
            .on_drag(move |s: &mut State, d: &mut Drag, _| {
                s.scrub(left + (d.x / d.w * span as f32).max(0.) as usize)
            })
            .child(
                el().size(width, 6.)
                    .absolute(0., 9.)
                    .fill(c(LINE))
                    .radius(3.),
            )
            .child(
                el().size((end - start).max(0.), 6.)
                    .absolute(start, 9.)
                    .fill(c(MINT).alpha(0.65))
                    .radius(3.),
            );
        for (f, _) in &e.keys {
            if (left..right).contains(f) {
                strip = strip.child(
                    el().absolute(at(*f) - 3., 8.)
                        .size(7., 8.)
                        .radius(2.)
                        .fill(c(LIGHT)),
                )
            }
        }
        strip = strip.child(
            el().size(3., 22.)
                .absolute(at(s.frame).clamp(0., width), 1.)
                .fill(c(LIGHT)),
        );
        return col()
            .size(w, 84. + markers::height(s))
            .fill(c(PANEL))
            .child(controls)
            .child(markers::ribbon(s, width))
            .child(el().px(20.).child(strip));
    }
    let mut track = el()
        .key("timeline")
        .size(width, 136. + extra)
        .cursor(Cursor::Pointer)
        .on_drag(move |s: &mut State, d: &mut Drag, _| {
            if matches!(d.phase, Phase::Down) {
                d.data_rect = [left as f32, span as f32, 0., 0.];
                let x = |f: usize| (f as f32 - left as f32) * d.w / span as f32;
                if (73.0..=98.).contains(&d.y)
                    && let Some((i, k)) = s
                        .edit
                        .keys
                        .iter()
                        .enumerate()
                        .filter(|(_, k)| (x(k.0) - d.x).abs() < 11.)
                        .min_by_key(|(_, k)| (x(k.0) - d.x).abs() as usize)
                {
                    d.data = 10. + i as f32;
                    d.data_rect[2] = k.0 as f32;
                } else if (73.0..=98.).contains(&d.y) && s.edit.keys.len() >= 2 {
                    s.curve_open = true;
                    s.fx_open = false;
                    s.tab = 0;
                } else if (24.0..73.).contains(&d.y) && (x(s.edit.start) - d.x).abs() < 9. {
                    d.data = 1.;
                    d.data_rect[2] = s.edit.start as f32;
                } else if (24.0..73.).contains(&d.y) && (x(s.edit.end) - d.x).abs() < 9. {
                    d.data = 2.;
                    d.data_rect[2] = s.edit.end as f32;
                } else if (123.0..148.).contains(&d.y) && s.edit.tracking.is_some() {
                    let mut best = 11.;
                    for (n, t) in s.edit.subjects().enumerate() {
                        for (edge, mode) in [(t.start, 6.), (t.end, 7.)] {
                            let dist = (x(edge) - d.x).abs();
                            if dist < best || (dist == best && mode == 6. && d.x >= x(edge)) {
                                best = dist;
                                d.data = mode;
                                d.data_xy[0] = n as f32;
                                d.data_rect[2] = edge as f32;
                            }
                        }
                    }
                    s.tab = 0;
                } else if d.y > 123. + extra && s.zoom > 1 {
                    d.data = 4.
                } else if d.y > 98. && s.edit.sound.track.is_some() {
                    let m = &s.edit.sound;
                    let t = (left as f32 + d.x / d.w * span as f32) / s.fps();
                    if (m.start..=m.start + m.duration).contains(&t) {
                        d.data = 3.;
                        d.data_rect[2] = m.start * s.fps();
                        s.tab = 3
                    }
                } else if d.y > 98. {
                    s.tab = 3;
                    d.data = 5.;
                }
            }
            let [base, len, origin, _] = d.data_rect;
            let moved = (origin + d.dx / d.w * len).round() as usize;
            let moved = if d.data >= 10. || matches!(d.data as usize, 1 | 2 | 6 | 7) {
                markers::snap(s, moved, d.w)
            } else {
                moved
            };
            let f = (base + d.x / d.w * len).round() as usize;
            let mode = d.data as usize;
            if mode >= 10
                && let Some(&(key, _)) = s.edit.keys.get(mode - 10)
                && keys::highlight(s, None).is_some_and(|r| r.contains(&key))
            {
                return keys::drag(s, d, None, key, moved);
            }
            if matches!(mode,1..=3|6|7|10..) && d.dx.abs() > 1. && d.data_rect[3] == 0. {
                s.begin();
                d.data_rect[3] = 1.
            }
            match mode {
                0 => s.scrub(f),
                1 | 2 if d.data_rect[3] != 0. => {
                    if mode == 1 {
                        s.edit.start = moved.min(s.edit.end - 1)
                    } else {
                        s.edit.end = moved.clamp(s.edit.start + 1, frames)
                    }
                    s.audio_changed();
                    if s.playing.is_none() {
                        s.scrub(if mode == 1 {
                            s.edit.start
                        } else {
                            s.edit.end - 1
                        })
                    }
                }
                3 if d.data_rect[3] != 0. => {
                    s.edit.sound.start = moved.min(frames - 1) as f32 / s.fps();
                    s.audio_changed()
                }
                4 => {
                    s.left = ((d.x / d.w * frames as f32) as usize)
                        .saturating_sub(span / 2)
                        .min(frames - span)
                }
                6 | 7 if d.data_rect[3] != 0. => {
                    if let Some(f) = s.edit.trim_subject(d.data_xy[0] as usize, mode == 6, moved) {
                        if s.playing.is_none() {
                            s.frame = f;
                        }
                        s.changed();
                    }
                }
                10.. => {
                    let i = mode - 10;
                    if i >= s.edit.keys.len() {
                        return;
                    }
                    if d.data_rect[3] != 0. {
                        let t = s.edit.retime(i, moved, frames);
                        if s.playing.is_none() {
                            s.frame = t
                        }
                        s.changed()
                    } else if matches!(d.phase, Phase::Up) {
                        s.scrub(s.edit.keys[i].0)
                    }
                }
                _ => {}
            }
        });
    let ticks = if w < 1200. { 8 } else { 10 };
    for i in 0..=ticks * 5 {
        let x = width * i as f32 / (ticks * 5) as f32;
        if i % 5 == 0 {
            let f = left + span * i / (ticks * 5);
            let time = timestamp(f.min(frames - 1), fps);
            let t = if (span as f64) < fps * ticks as f64 || f as f64 >= 3600. * fps {
                time
            } else {
                time[3..8].into()
            };
            track = track.child(
                mono(t.clone(), 10., DIM)
                    .absolute((x - 15.).clamp(0., width - t.len() as f32 * 6.5), 0.),
            )
        }
        track = track.child(
            el().size(1., if i % 5 == 0 { 7. } else { 4. })
                .fill(c(0x505560))
                .absolute(x, 16.),
        );
    }
    let mut film = el()
        .size(width, 46.)
        .absolute(0., 26.)
        .fill(c(BG))
        .clip_rounded(5.);
    let tile = width / s.strip.len().max(1) as f32;
    for (i, pic) in s.strip.iter().enumerate() {
        film = film.child(
            el().size(tile, 46.)
                .absolute(tile * i as f32, 0.)
                .pixels_fit(pic, SurfaceFit::Fill),
        )
    }
    track = track.child(film);
    let (x1, x2) = (at(e.start).max(0.).min(width), at(e.end).max(0.).min(width));
    for (x, len) in [(0., x1), (x2, width - x2)] {
        if len > 0. {
            track = track.child(el().size(len, 46.).absolute(x, 26.).fill(c(BG).alpha(0.75)))
        }
    }
    if x2 > x1 {
        track = track.child(
            el().size(x2 - x1, 46.)
                .absolute(x1, 26.)
                .radius(4.)
                .border(1.5, c(MINT)),
        );
        for x in [at(e.start), at(e.end)] {
            if (0.0..=width).contains(&x) {
                track = track.child(
                    el().size(9., 46.)
                        .absolute(x - 4.5, 26.)
                        .fill(c(MINT))
                        .radius(3.)
                        .child(el().size(2., 16.).absolute(3.5, 15.).fill(c(INK))),
                );
            }
        }
    }
    track = track.child(
        el().size(width, 22.)
            .absolute(0., 75.)
            .fill(c(FAINT))
            .radius(4.),
    );
    if e.keys.is_empty() {
        track = track.child(label("K   Add camera keyframe", 11., 500., DIM).absolute(9., 79.))
    }
    track = connection::lane(track, e, &e.keys, at, width, 78., Some(s.frame));
    let selection = keys::highlight(s, None);
    for (i, (f, _)) in e.keys.iter().enumerate() {
        let preview = keys::preview(s, &selection, *f);
        if (left..right).contains(&preview) {
            let x = at(preview);
            let prev = i
                .checked_sub(1)
                .map_or(f32::INFINITY, |j| x - at(e.keys[j].0));
            let next = e.keys.get(i + 1).map_or(f32::INFINITY, |k| at(k.0) - x);
            let size = if *f == s.frame {
                18.
            } else {
                prev.min(next).clamp(6., 18.)
            };
            track = track.child(
                icon(&KEY, size)
                    .absolute(x - size * 0.5, 86. - size * 0.5)
                    .color(c(if selection.as_ref().is_some_and(|r| r.contains(f)) {
                        fx::GOLD
                    } else if *f == s.frame {
                        LIGHT
                    } else {
                        MINT
                    })),
            )
        }
    }
    let m = &e.sound;
    track = track.child(
        el().size(width, 22.)
            .absolute(0., 100.)
            .fill(c(FAINT))
            .radius(4.),
    );
    if let Some(path) = &m.track {
        let x = at((m.start * s.fps()).round() as usize).max(0.);
        let end = at(((m.start + m.duration) * s.fps()).round() as usize).min(width);
        if end > x {
            track = track.child(
                el().size(end - x, 22.)
                    .absolute(x, 100.)
                    .fill(c(0x51457c))
                    .clip_rounded(4.)
                    .child(
                        label(
                            path.file_name().unwrap_or_default().to_string_lossy(),
                            11.,
                            500.,
                            LIGHT,
                        )
                        .absolute(10., 4.),
                    ),
            );
        }
    } else {
        track = track.child(label("+   Add music", 11., 500., 0xc5b6ff).absolute(9., 104.))
    }
    if e.tracking.is_some() {
        track = track.child(
            el().size(width, 22.)
                .absolute(0., 125.)
                .fill(c(FAINT))
                .radius(4.),
        );
    }
    for (i, t) in e.subjects().enumerate() {
        let window = e.handles(i).unwrap();
        let a = at(window.start).max(0.);
        let b = at(window.end).min(width);
        if b > a {
            track = track.child(
                el().size(b - a, 22.)
                    .absolute(a, 125.)
                    .fill(c(0x23384d))
                    .radius(4.),
            )
        }
        let x = at(t.start).max(0.);
        let y = at(t.end).min(width);
        if y > x {
            let title = format!(
                "Subject {}   ·   {:.2} s",
                i + 1,
                (t.end - t.start) as f64 / fps
            );
            track = track.child(
                el().size(y - x, 22.)
                    .absolute(x, 125.)
                    .fill(c(if t.contains(s.frame) {
                        0x336796
                    } else {
                        0x2c547e
                    }))
                    .clip_rounded(4.)
                    .child(label(title, 11., 550., LIGHT).absolute(12., 4.)),
            );
            let mut start = t.start;
            while start < t.end {
                if !t.estimated(start) {
                    start += 1;
                    continue;
                }
                let mut stop = start + 1;
                while stop < t.end && t.estimated(stop) {
                    stop += 1
                }
                let x = at(start).max(0.);
                let w = at(stop).min(width) - x;
                if w > 0.5 {
                    track = track.child(el().size(w, 3.).absolute(x, 144.).fill(c(0xffbf75)))
                }
                start = stop;
            }
            for edge in [at(t.start), at(t.end)] {
                if (0.0..=width).contains(&edge) {
                    track = track.child(
                        el().size(10., 22.)
                            .absolute(edge - 5., 125.)
                            .fill(c(BLUE))
                            .radius(3.)
                            .child(el().size(2., 10.).absolute(4., 6.).fill(c(INK))),
                    )
                }
            }
        }
    }
    if s.zoom > 1 {
        track = track
            .child(
                el().size(width, 5.)
                    .absolute(0., 127. + extra)
                    .fill(c(LINE))
                    .radius(2.),
            )
            .child(
                el().size(width * span as f32 / frames as f32, 5.)
                    .absolute(width * left as f32 / frames as f32, 127. + extra)
                    .fill(c(DIM))
                    .radius(2.),
            )
    }
    if (left..right).contains(&s.frame) {
        let x = at(s.frame);
        track = track
            .child(
                el().size(2., 108. + extra)
                    .absolute(x - 1., 14.)
                    .fill(c(LIGHT)),
            )
            .child(
                el().size(10., 10.)
                    .radius(3.)
                    .absolute(x - 5., 10.)
                    .fill(c(LIGHT)),
            );
    }
    let status = if !s.status.is_empty() {
        s.status.clone()
    } else {
        format!(
            "In  {}     Out  {}     ·     {:.2} s",
            timestamp(e.start, fps),
            timestamp(e.end - 1, fps),
            clip.seconds(e.end - e.start)
        )
    };
    col().size(w,222.+extra+markers::height(s)).fill(c(PANEL)).child(controls).child(markers::ribbon(s,width))
        .child(el().px(20.).child(track))
        .child(row().h(34.).center_y().px(20.).child(label(status.chars().take(98).collect::<String>(),11.,500.,DIM)).child(spacer()).child(label("Space   Play / pause      I   In      O   Out      K   Keyframe      B   Compare",11.,450.,DIM)))
}
pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let (w, h) = cx.window_size();
    if let Some(g) = &s.guide {
        return guide::view(g, w, h);
    }
    if s.projects {
        return projects(s, w, h);
    }
    let multi = s.studio.active;
    let panel = if multi {
        h - 62. - sequence::height(s)
    } else if s.clip.is_some() && s.focus && s.edit.format == 1 {
        h - 146. - markers::height(s)
    } else {
        h - 284. - track_height(s) - markers::height(s)
    };
    let mut main = col()
        .size(w, h)
        .fill(c(BG))
        .child(header(s))
        .child(line())
        .child(
            row()
                .size(w, panel)
                .child(library(s, panel, w, h))
                .child(if multi {
                    sequence::monitor(s, w - LEFT - RIGHT, panel)
                } else {
                    monitor(s, w - LEFT - RIGHT, panel)
                })
                .child(if s.markers.open {
                    markers::inspector(s, panel)
                } else if multi && let Some(p) = &s.studio.captions {
                    captions::inspector(s, p, panel)
                } else if multi {
                    sequence::inspector(s, panel)
                } else {
                    inspector(s, panel)
                }),
        )
        .child(line())
        .child(if multi {
            sequence::timeline(s, w)
        } else {
            timeline(s, w)
        })
        .on_drop_files(|s: &mut State, files, _| s.import(files));
    if let Some((x, title)) = &s.studio.ghost {
        main = main.child(
            row()
                .absolute((x - 67.).clamp(2., w - 138.), h - 195.)
                .size(134., 28.)
                .radius(6.)
                .center()
                .fill(c(MINT))
                .child(label(title, 12., 650., INK)),
        );
    }
    let Some((x, y, f)) = s.menu else { return main };
    let action = |key: &str, title: &str, run: fn(&mut State, usize)| {
        base(key, title)
            .w(194.)
            .child(label(title, 13., 500., LIGHT))
            .on_press(move |s: &mut State| {
                s.menu = None;
                run(s, f)
            })
    };
    let menu = col()
        .w(210.)
        .px(8.)
        .py(8.)
        .gap(3.)
        .absolute(x.clamp(4., w - 216.), y.clamp(4., h - 304.))
        .radius(10.)
        .fill(c(PANEL))
        .border(1., c(LINE))
        .child(mono(
            format!("  {}", timestamp(f, s.fps() as f64)),
            12.,
            MINT,
        ))
        .child(line())
        .child(action("menu-marker", "Add marker    P", |s, f| {
            s.seek(f);
            s.markers.open = true;
            markers::add(s)
        }))
        .child(action(
            "menu-key",
            if s.edit.tracking_at(f) {
                "Convert track to keys"
            } else if s.edit.keys.iter().any(|k| k.0 == f) {
                "Remove keyframe"
            } else {
                "Add keyframe"
            },
            |s, f| {
                if s.edit.tracking_at(f) {
                    s.change(Edit::bake_track)
                } else {
                    s.change(|e| e.toggle_key(f))
                }
            },
        ))
        .child(action("menu-track", "Track subject here", |s, f| {
            s.seek(f);
            s.arm()
        }))
        .child(action("menu-in", "Set in point", |s, f| {
            s.change(|e| {
                e.start = f;
                e.end = e.end.max(f + 1)
            })
        }))
        .child(action("menu-out", "Set out point", |s, f| {
            s.change(|e| {
                e.end = f + 1;
                e.start = e.start.min(f)
            })
        }))
        .child(line())
        .child(action("menu-zoom", "Reset zoom", |s, f| {
            s.magnification = 1.;
            if s.edit.format != 3 {
                s.change(|e| {
                    let mut cam = e.at(f);
                    cam[3] = 100.;
                    e.set_camera(f, cam, false)
                })
            }
        }))
        .child(action("menu-color", "Compare color", |s, _| {
            s.before = !s.before;
            s.refresh()
        }))
        .child(
            base("menu-still", "Save frame")
                .w(194.)
                .child(label("Save frame…", 13., 500., LIGHT))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.menu = None;
                    s.seek(f);
                    export_dialog(s, tx, true)
                }),
        );
    main.child(
        el().key("dismiss")
            .size(w, h)
            .absolute(0., 0.)
            .on_press(|s: &mut State| s.menu = None)
            .on_secondary_press(|s: &mut State, _, _| s.menu = None),
    )
    .child(menu)
}
