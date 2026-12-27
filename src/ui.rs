use crate::queue::{Job, State, Status, bytes};
use rune::{
    Color, Cx, El, ScrollSpec, Shape, TextStyle, canvas_with, col, el, row, text, text_input,
};
const INK: u32 = 0x151411;
const PAPER: u32 = 0xf5edda;
const YELLOW: u32 = 0xffd32c;
const PANEL: u32 = 0x201e19;
const LINE: u32 = 0x3c382e;
const MUTED: u32 = 0xa8a294;
fn c(n: u32) -> Color {
    Color::srgb(n)
}
fn label(s: impl Into<String>, size: f32, weight: f32, color: u32) -> El {
    text(s.into())
        .font(TextStyle::new(size, weight))
        .color(c(color))
}
fn meta(s: impl Into<String>) -> El {
    label(s, 12., 400., MUTED).truncate()
}
fn button(s: &str, primary: bool, f: impl Fn(&mut State) + 'static) -> El {
    row()
        .h(32.)
        .px(13.)
        .items_center()
        .radius(5.)
        .fill(c(if primary { YELLOW } else { PANEL }))
        .border(1., c(if primary { YELLOW } else { LINE }))
        .hover_fill(c(if primary { 0xffe574 } else { 0x353127 }))
        .child(label(s, 12., 650., if primary { INK } else { PAPER }))
        .role("button")
        .focusable(true)
        .on_press(f)
}
fn space() -> El {
    el().grow(1.)
}
fn rule() -> El {
    el().h(1.).w_full().fill(c(LINE))
}
fn input(
    value: &rune::TextEdit,
    key: &str,
    placeholder: &str,
    edit: impl Fn(&mut State) -> &mut rune::TextEdit + 'static,
) -> El {
    text_input(value, TextStyle::new(14., 400.))
        .key(key.to_owned())
        .placeholder(placeholder, c(0x878171))
        .on_edit(edit)
        .h(44.)
        .w_full()
        .px(13.)
        .radius(5.)
        .fill(c(0x161511))
        .border(1., c(LINE))
        .color(c(PAPER))
        .single_line()
        .align_y(rune::Align::Center)
}
fn chart(s: &State) -> El {
    let highest = s.history.iter().copied().fold(0., f64::max).max(1.);
    let samples = s.history.clone();
    let trace = canvas_with(move |sz, _| {
        let edge = 5.;
        let w = sz[0].max(2. * edge);
        let h = sz[1].max(2. * edge);
        let y = |v: f64| h - edge - (v / highest) as f32 * (h - 2. * edge);
        let mut shape = Shape::new();
        for v in [0., highest * 0.5, highest] {
            shape = shape.stroke(vec![[edge, y(v)], [w - edge, y(v)]], 0.6, c(0x383833));
        }
        let x = |i: usize| edge + i as f32 * (w - 2. * edge) / (samples.len() - 1).max(1) as f32;
        let points = samples
            .iter()
            .enumerate()
            .map(|(i, v)| [x(i), y(*v)])
            .collect::<Vec<_>>();
        if points.len() > 1 {
            shape = shape.stroke(points.clone(), 2.7, c(YELLOW));
        }
        if let Some(p) = points.last() {
            shape = shape.fill(
                (0..16)
                    .map(|i| {
                        let a = i as f32 * std::f32::consts::TAU / 16.;
                        [p[0] + 3.5 * a.cos(), p[1] + 3.5 * a.sin()]
                    })
                    .collect::<Vec<_>>(),
                c(YELLOW),
            )
        }
        shape
    })
    .h(83.)
    .w_full()
    .label("Actual recent aggregate throughput samples");
    col()
        .w_full()
        .gap(8.)
        .child(
            row()
                .items_center()
                .child(label("TRANSFER RATE", 11., 650., MUTED))
                .child(space())
                .child(meta(if s.history.is_empty() {
                    "Awaiting data".into()
                } else {
                    format!("Peak {}/s", bytes(highest as u64))
                })),
        )
        .child(trace)
        .child(
            row()
                .child(meta("Recent samples"))
                .child(space())
                .child(meta("Now")),
        )
}
fn meter(s: &State) -> El {
    let speed = bytes(s.rate as u64);
    let (number, unit) = speed.split_once(' ').unwrap_or((&speed, "B"));
    row()
        .w_full()
        .gap(26.)
        .items_center()
        .padding(22.)
        .radius(8.)
        .fill(c(0x232322))
        .border(1., c(0x3c3b34))
        .child(
            col()
                .w(280.)
                .gap(5.)
                .child(
                    row()
                        .items_center()
                        .gap(8.)
                        .child(el().size(7., 7.).radius(4.).fill(c(YELLOW)))
                        .child(label("LIVE THROUGHPUT", 11., 700., YELLOW)),
                )
                .child(
                    row()
                        .items_end()
                        .gap(8.)
                        .child(
                            text(number.to_owned())
                                .font(TextStyle::new(58., 750.).mono().tracking(-2.))
                                .color(c(PAPER)),
                        )
                        .child(label(format!("{unit}/s"), 17., 650., MUTED)),
                )
                .child(meta(format!(
                    "{} added this session",
                    bytes(s.session_bytes)
                ))),
        )
        .child(el().w(1.).h(112.).fill(c(0x3c3b34)))
        .child(col().grow(1.).min_w(0.).child(chart(s)))
}
fn progress(j: &Job) -> El {
    let ratio = j
        .total
        .filter(|t| *t > 0)
        .map(|t| j.downloaded as f32 / t as f32)
        .unwrap_or(0.)
        .clamp(0., 1.);
    let color = if j.status == Status::Completed {
        0x9acb91
    } else if j.status == Status::Failed {
        0xef705d
    } else {
        YELLOW
    };
    let mut b = row().w_full().h(6.).radius(2.).fill(c(0x3b372d));
    if ratio > 0. {
        b = b.child(el().grow(ratio).h_full().radius(2.).fill(c(color)));
    }
    if ratio < 1. {
        b = b.child(el().grow(1. - ratio));
    }
    b
}
fn job_row(j: &Job, selected: bool) -> El {
    let color = match j.status {
        Status::Completed => 0x9acb91,
        Status::Downloading => YELLOW,
        Status::Failed => 0xef705d,
        _ => MUTED,
    };
    let id = j.id.clone();
    let id2 = id.clone();
    let id3 = id.clone();
    let mut actions = row().w(138.).items_center().gap(5.);
    match j.status {
        Status::Queued | Status::Downloading => {
            actions = actions
                .child(button("Pause", false, move |s| s.pause(&id)))
                .child(button("Cancel", false, move |s| s.cancel(&id2)));
        }
        Status::Paused | Status::Failed => {
            actions = actions
                .child(button(
                    if j.status == Status::Failed {
                        "Retry"
                    } else {
                        "Resume"
                    },
                    true,
                    move |s| s.resume(&id),
                ))
                .child(button("Cancel", false, move |s| s.cancel(&id2)));
        }
        Status::Completed => {
            actions = actions.child(label("✓ Saved", 12., 600., 0x9acb91));
        }
        _ => {
            actions = actions.child(meta(j.status.label()));
        }
    }
    let size = format!(
        "{} / {}",
        bytes(j.downloaded),
        j.total.map(bytes).unwrap_or_else(|| "Unknown".into())
    );
    let eta = if j.speed > 0. {
        j.total
            .map(|t| {
                format!(
                    "{}s left",
                    (t.saturating_sub(j.downloaded) as f64 / j.speed).ceil() as u64
                )
            })
            .unwrap_or_default()
    } else {
        String::new()
    };
    let mut info = col()
        .grow(0.46)
        .min_w(0.)
        .gap(5.)
        .child(label(j.name(), 14., 650., PAPER).truncate())
        .child(meta(j.host()));
    let progress_column = col()
        .grow(0.54)
        .min_w(0.)
        .gap(6.)
        .child(progress(j))
        .child(meta(size));
    if !j.error.is_empty() {
        info = info.child(label(&j.error, 11., 500., 0xef705d).wrap());
    }
    row()
        .w_full()
        .items_center()
        .gap(14.)
        .padding(13.)
        .fill(c(if selected { 0x2c2719 } else { INK }))
        .hover_fill(c(0x26221a))
        .child(el().w(3.).h(54.).radius(2.).fill(c(color)))
        .child(
            col()
                .w(42.)
                .gap(3.)
                .center()
                .child(label(
                    if j.status == Status::Completed {
                        "✓"
                    } else {
                        "↓"
                    },
                    25.,
                    700.,
                    color,
                ))
                .child(meta(
                    j.destination
                        .extension()
                        .and_then(|x| x.to_str())
                        .unwrap_or("FILE")
                        .to_uppercase(),
                )),
        )
        .child(info)
        .child(progress_column)
        .child(
            col()
                .w(112.)
                .gap(4.)
                .child(label(j.status.label(), 13., 700., color))
                .child(meta(if j.speed > 0. {
                    format!("{}/s", bytes(j.speed as u64))
                } else {
                    eta.clone()
                }))
                .child(meta(eta)),
        )
        .child(actions)
        .on_press(move |s: &mut State| s.selected = Some(id3.clone()))
}
pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let active = s
        .jobs
        .iter()
        .filter(|j| {
            matches!(
                j.status,
                Status::Downloading | Status::Queued | Status::Pausing
            )
        })
        .count();
    let running = s
        .jobs
        .iter()
        .filter(|j| matches!(j.status, Status::Downloading | Status::Pausing))
        .count();
    let done = s
        .jobs
        .iter()
        .filter(|j| j.status == Status::Completed)
        .count();
    let mut top = row()
        .w_full()
        .h(51.)
        .px(18.)
        .gap(12.)
        .items_center()
        .fill(c(0x0d0c09))
        .child(el().w(70.))
        .child(el().size(31., 31.).pixels(&s.logo))
        .child(label("BAM!", 21., 850., PAPER))
        .child(el().w(1.).h(24.).fill(c(LINE)));
    for (i, name, num) in [
        (0, "All", s.jobs.len()),
        (1, "In flight", active),
        (2, "Completed", done),
        (3, "Settings", 0),
    ] {
        let active = s.tab == i;
        top = top.child(
            row()
                .items_center()
                .gap(6.)
                .h(31.)
                .px(9.)
                .radius(5.)
                .fill(c(if active { 0x373020 } else { 0x0d0c09 }))
                .hover_fill(c(PANEL))
                .child(label(
                    name,
                    12.,
                    if active { 700. } else { 500. },
                    if active { YELLOW } else { PAPER },
                ))
                .child(label(
                    if i == 3 {
                        String::new()
                    } else {
                        num.to_string()
                    },
                    10.,
                    600.,
                    MUTED,
                ))
                .on_press(move |s: &mut State| s.tab = i),
        );
    }
    top = top.child(space()).child(button(
        if s.show_add { "− New" } else { "+ New" },
        true,
        |s| {
            s.tab = 0;
            s.show_add = !s.show_add;
        },
    ));
    let mut main = col()
        .grow(1.)
        .min_w(0.)
        .min_h(0.)
        .padding(23.)
        .gap(15.)
        .fill(c(INK));
    if s.tab == 3 {
        main = main
            .child(label("Preferences", 30., 750., PAPER))
            .child(meta("Your files. Your machine."))
            .child(rule())
            .child(
                col()
                    .padding(18.)
                    .gap(14.)
                    .radius(8.)
                    .fill(c(PANEL))
                    .child(label("Default folder", 15., 650., PAPER))
                    .child(input(
                        &s.destination,
                        "destination",
                        "Absolute folder path",
                        |s| &mut s.destination,
                    ))
                    .child(
                        row()
                            .gap(8.)
                            .items_center()
                            .child(meta("Concurrent downloads"))
                            .child(space())
                            .child(button("1", s.parallel == 1, |s| {
                                s.parallel = 1;
                                s.save();
                            }))
                            .child(button("2", s.parallel == 2, |s| {
                                s.parallel = 2;
                                s.save();
                            })),
                    )
                    .child(rule())
                    .child(
                        row()
                            .gap(8.)
                            .items_center()
                            .child(meta("Connections per file"))
                            .child(space())
                            .child(button("1", s.segments == 1, |s| {
                                s.segments = 1;
                                s.save();
                            }))
                            .child(button("2", s.segments == 2, |s| {
                                s.segments = 2;
                                s.save();
                            }))
                            .child(button("4", s.segments == 4, |s| {
                                s.segments = 4;
                                s.save();
                            })),
                    )
                    .child(meta(
                        "One active file per origin. Ranges require a stable strong validator.",
                    ))
                    .child(button("Save settings", true, |s| {
                        if s.save() {
                            s.message = "Settings saved".into()
                        }
                    })),
            );
    } else {
        main = main.child(
            row()
                .items_center()
                .child(
                    col()
                        .gap(3.)
                        .child(label(
                            match s.tab {
                                1 => "In flight",
                                2 => "Completed",
                                _ => "Downloads",
                            },
                            30.,
                            750.,
                            PAPER,
                        ))
                        .child(meta(format!("{active} in flight   /   {done} complete"))),
                )
                .child(space())
                .child(label(
                    format!("{} / {} slots", running, s.parallel),
                    11.,
                    700.,
                    YELLOW,
                )),
        );
        main = main.child(meter(s));
        if s.show_add {
            main = main
                .child(
                    row()
                        .gap(10.)
                        .items_center()
                        .child(
                            input(&s.url, "url", "Paste a download URL…", |s| &mut s.url).grow(1.),
                        )
                        .child(button("Download", true, State::add)),
                )
                .child(
                    row()
                        .items_center()
                        .child(meta(format!("Save to {}", s.destination.text)))
                        .child(space())
                        .child(meta("ENTER to add")),
                );
        }
        let jobs: Vec<_> = s
            .jobs
            .iter()
            .filter(|j| match s.tab {
                1 => matches!(
                    j.status,
                    Status::Downloading
                        | Status::Queued
                        | Status::Pausing
                        | Status::Paused
                        | Status::Failed
                ),
                2 => j.status == Status::Completed,
                _ => true,
            })
            .collect();
        main = main
            .child(
                row()
                    .items_center()
                    .child(label("TRANSFER QUEUE", 11., 700., MUTED))
                    .child(space())
                    .child(label(format!("{:02} FILES", jobs.len()), 11., 700., YELLOW)),
            )
            .child(rule());
        let mut list = col().grow(1.).min_h(0.).gap(0.).scroll(ScrollSpec {
            stick_bottom: false,
        });
        if jobs.is_empty() {
            list = list.child(
                col()
                    .w_full()
                    .grow(1.)
                    .center()
                    .gap(9.)
                    .child(label("BAM.", 42., 800., YELLOW))
                    .child(label("Your queue is clear.", 18., 650., PAPER))
                    .child(meta("Drop a link into the field above to get started.")),
            );
        } else {
            for (i, j) in jobs.iter().enumerate() {
                if i > 0 {
                    list = list.child(rule())
                }
                list = list.child(job_row(j, s.selected.as_ref() == Some(&j.id)));
            }
        }
        main = main.child(list);
    }
    if !s.message.is_empty() {
        main = main.child(label(&s.message, 13., 500., YELLOW).wrap());
    }
    col().w_full().h_full().child(top).child(rule()).child(main)
}
