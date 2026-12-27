use crate::queue::{Job, State, Status, bytes};
use rune::{
    Color, Cx, El, ScrollSpec, Shape, TextStyle, canvas_with, col, el, row, text, text_input,
};
const PAPER: u32 = 0xf7f1dc;
const INK: u32 = 0x171511;
const YELLOW: u32 = 0xffd900;
const MUTED: u32 = 0x5c584e;
const BORDER: u32 = 0x99917e;
const RED: u32 = 0xc43631;
fn c(n: u32) -> Color {
    Color::srgb(n)
}
fn label(s: impl Into<String>, size: f32, weight: f32, color: u32) -> El {
    text(s.into())
        .font(TextStyle::new(size, weight))
        .color(c(color))
}
fn meta(s: impl Into<String>) -> El {
    label(s, 12., 500., MUTED).truncate()
}
fn space() -> El {
    el().grow(1.)
}
fn rule() -> El {
    el().h(1.).w_full().fill(c(INK))
}
fn bold_rule() -> El {
    el().h(2.).w_full().fill(c(INK))
}
fn button(s: &str, primary: bool, f: impl Fn(&mut State) + 'static) -> El {
    row()
        .h(35.)
        .px(12.)
        .gap(8.)
        .items_center()
        .center()
        .radius(8.)
        .fill(c(if primary { YELLOW } else { PAPER }))
        .border(
            if primary { 1.8 } else { 1. },
            c(if primary { INK } else { BORDER }),
        )
        .hover_fill(c(if primary { 0xffe65a } else { 0xede5cc }))
        .role("button")
        .focusable(true)
        .child(label(s, 13., 750., INK))
        .on_press(f)
}
fn input(
    value: &rune::TextEdit,
    key: &str,
    placeholder: &str,
    edit: impl Fn(&mut State) -> &mut rune::TextEdit + 'static,
) -> El {
    text_input(value, TextStyle::new(13., 500.))
        .key(key.to_owned())
        .placeholder(placeholder, c(MUTED))
        .on_edit(edit)
        .h(37.)
        .w_full()
        .px(11.)
        .radius(5.)
        .fill(c(0xfffaea))
        .border(1., c(INK))
        .color(c(INK))
        .single_line()
        .align_y(rune::Align::Center)
}
use crate::files::{Kind, icon};
fn file_ext(j: &Job) -> String {
    j.destination
        .extension()
        .and_then(|x| x.to_str())
        .unwrap_or("file")
        .to_uppercase()
}
fn percent(j: &Job) -> Option<u64> {
    if j.status == Status::Completed {
        return Some(100);
    }
    j.total
        .filter(|t| *t > 0)
        .map(|t| ((j.downloaded as u128 * 100 / t as u128).min(100)) as u64)
}
fn small_progress(j: &Job) -> El {
    let p = percent(j).unwrap_or(0) as f32 / 100.;
    let mut path = row()
        .h(10.)
        .w_full()
        .radius(5.)
        .fill(c(PAPER))
        .border(1.3, c(INK));
    if p > 0. {
        path = path.child(el().grow(p).h_full().radius(5.).fill(c(INK)));
    }
    if p < 1. {
        path = path.child(el().grow(1. - p));
    }
    path
}
fn receipt(j: &Job, selected: bool) -> El {
    let id = j.id.clone();
    let active = matches!(
        j.status,
        Status::Downloading | Status::Pausing | Status::Paused
    );
    let status = match j.status {
        Status::Downloading => format!("{}/s", bytes(j.speed as u64)),
        _ => j.status.label().to_string(),
    };
    let info = col()
        .grow(1.)
        .min_w(0.)
        .gap(3.)
        .child(label(j.name(), 13., 800., INK).truncate())
        .child(meta(if active {
            format!(
                "{} / {}",
                bytes(j.downloaded),
                j.total.map(bytes).unwrap_or_else(|| "Unknown".into())
            )
        } else {
            status.clone()
        }));
    let info = if j.status == Status::Completed {
        info
    } else {
        info.child(small_progress(j))
    };
    row()
        .w_full()
        .gap(8.)
        .items_center()
        .padding(8.)
        .radius(7.)
        .fill(c(if selected { 0xffe77a } else { PAPER }))
        .hover_fill(c(0xf2e5b9))
        .child(icon(&file_ext(j), 42.))
        .child(info)
        .child(
            col()
                .w(64.)
                .gap(3.)
                .child(label(
                    percent(j).map(|v| format!("{v}%")).unwrap_or("—".into()),
                    18.,
                    800.,
                    INK,
                ))
                .child(
                    label(
                        if j.status == Status::Completed {
                            bytes(j.downloaded)
                        } else {
                            status
                        },
                        10.,
                        550.,
                        MUTED,
                    )
                    .truncate(),
                ),
        )
        .role("button")
        .focusable(true)
        .on_press(move |s: &mut State| {
            s.selected = Some(id.clone());
            s.details = false;
            s.tab = 0;
        })
}
fn group(title: &str, jobs: Vec<&Job>, s: &State) -> El {
    let name = title.to_owned();
    let collapsed = s.collapsed.contains(title);
    let mut g = col().w_full().gap(6.).child(
        row()
            .items_center()
            .gap(7.)
            .child(label(if collapsed { "▸" } else { "▾" }, 12., 700., INK))
            .child(label(format!("{title} ({})", jobs.len()), 16., 800., INK).truncate())
            .child(el().grow(1.).h(1.5).fill(c(INK)))
            .role("button")
            .focusable(true)
            .on_press(move |s: &mut State| {
                if !s.collapsed.remove(&name) {
                    s.collapsed.insert(name.clone());
                }
            }),
    );
    if !collapsed {
        for j in jobs {
            g = g.child(receipt(j, s.selected.as_ref() == Some(&j.id)))
        }
    }
    g
}
fn composer(s: &State) -> El {
    let p = s.batch_preview();
    let count = p.urls.len();
    let valid = count > 0 && p.invalid == 0 && p.duplicates == 0 && !p.overflow;
    let note = if p.overflow {
        format!(
            "Maximum {} links / 128 KB per batch",
            crate::queue::MAX_BATCH
        )
    } else {
        format!(
            "{count} valid   ·   {} invalid   ·   {} duplicates",
            p.invalid, p.duplicates
        )
    };
    let folder = row()
        .h(37.)
        .px(12.)
        .center()
        .radius(6.)
        .border(1., c(BORDER))
        .fill(c(PAPER))
        .hover_fill(c(0xede5cc))
        .child(label("Choose…", 13., 700., INK))
        .role("button")
        .focusable(true)
        .on_press(|s: &mut State, tx: &mut rune::Tx| {
            let options = rune::FileDialogOptions {
                title: "Download destination".into(),
                directory: Some(std::path::PathBuf::from(&s.compose_dest.text)),
                ..Default::default()
            };
            tx.open_folder(options, |s: &mut State, result, _| {
                if let Ok(Some(path)) = result {
                    s.compose_dest = rune::TextEdit::new(path.to_string_lossy().as_ref());
                }
            });
        });
    let mut area = col()
        .grow(1.)
        .min_w(0.)
        .padding(22.)
        .gap(14.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            row()
                .items_center()
                .child(label("Add downloads", 29., 850., INK))
                .child(space())
                .child(button("Cancel", false, |s| s.show_add = false)),
        )
        .child(bold_rule())
        .child(label("Download links", 14., 750., INK))
        .child(meta("Paste one HTTP or HTTPS link per line."))
        .child(
            text_input(&s.url, TextStyle::new(12., 500.).mono())
                .key("url")
                .placeholder("https://example.com/file.zip", c(MUTED))
                .return_inserts_newline(true)
                .on_edit(|s: &mut State| &mut s.url)
                .h(135.)
                .w_full()
                .padding(10.)
                .fill(c(0xfffaea))
                .border(1.5, c(INK))
                .radius(6.)
                .color(c(INK)),
        )
        .child(label(
            note,
            12.,
            650.,
            if p.invalid > 0 || p.duplicates > 0 || p.overflow {
                RED
            } else {
                MUTED
            },
        ))
        .child(label("Batch label (optional)", 14., 750., INK))
        .child(
            input(&s.batch_label, "batch-label", "e.g. Studio assets", |s| {
                &mut s.batch_label
            })
            .min_h(37.),
        )
        .child(label("Destination", 14., 750., INK))
        .child(
            row()
                .items_center()
                .gap(8.)
                .child(
                    input(
                        &s.compose_dest,
                        "compose-dest",
                        "Absolute folder path",
                        |s| &mut s.compose_dest,
                    )
                    .grow(1.),
                )
                .child(folder),
        );
    if valid {
        area = area.child(button(
            &format!(
                "Enqueue {count} download{}",
                if count == 1 { "" } else { "s" }
            ),
            true,
            State::add,
        ))
    } else {
        area = area.child(
            el().h(35.)
                .center()
                .radius(6.)
                .fill(c(0xe4deca))
                .child(label("Review links to enqueue", 13., 650., MUTED)),
        )
    }
    area
}
fn blocks(j: &Job) -> El {
    let fill = percent(j);
    let n = 17;
    let count = fill.map(|p| p as f32 * n as f32 / 100.);
    let mut r = row().gap(4.).w_full().h(23.);
    for i in 0..n {
        let f = count.map(|p| (p - i as f32).clamp(0., 1.)).unwrap_or(0.);
        let mut b = row().grow(1.).h_full().border(1.6, c(INK));
        if f > 0. {
            b = b.child(
                el().grow(f)
                    .h_full()
                    .fill(c(if f >= 1. { INK } else { YELLOW })),
            );
        }
        if f < 1. {
            b = b.child(el().grow(1. - f));
        }
        r = r.child(b);
    }
    r.label("Downloaded-byte proportion, not network segments")
}
fn spark(points: Vec<f64>) -> El {
    let peak = points.iter().copied().fold(0., f64::max).max(1.);
    canvas_with(move |sz, _| {
        let w = sz[0].max(4.);
        let h = sz[1].max(6.);
        let mut shape =
            Shape::new().stroke(vec![[2., 2.], [2., h - 2.], [w - 2., h - 2.]], 1., c(INK));
        if points.len() > 1 {
            let xy = points
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    [
                        2. + i as f32 * (w - 4.) / (points.len() - 1) as f32,
                        h - 2. - (*v / peak) as f32 * (h - 9.),
                    ]
                })
                .collect::<Vec<_>>();
            let mut area = vec![[2., h - 2.]];
            area.extend(xy.iter().copied());
            area.push([w - 2., h - 2.]);
            shape = shape.fill(area, c(YELLOW)).stroke(xy, 2.4, c(INK));
        }
        shape
    })
    .w_full()
    .h(49.)
    .label("Actual transfer speed history")
}
fn metric(v: String, title: &str) -> El {
    let font = if v.chars().count() > 15 { 16. } else { 21. };
    col()
        .grow(1.)
        .min_w(0.)
        .gap(2.)
        .child(label(v, font, 850., INK).truncate())
        .child(meta(title))
}
fn inspector(s: &State, j: &Job) -> El {
    let pct = percent(j).map(|p| format!("{p}%")).unwrap_or("—".into());
    let id = j.id.clone();
    let id2 = id.clone();
    let id3 = id.clone();
    let choice = id.clone();
    let samples = s.job_history.get(&j.id).cloned().unwrap_or_default();
    let avg = if samples.is_empty() {
        0.
    } else {
        samples.iter().sum::<f64>() / samples.len() as f64
    };
    let rate = samples.last().copied().unwrap_or(j.speed);
    let speed = if j.status == Status::Downloading {
        format!("{}/s", bytes(rate as u64))
    } else {
        "—".into()
    };
    let eta = if rate > 0. && j.status == Status::Downloading {
        j.total
            .map(|t| {
                format!(
                    "{} sec",
                    (t.saturating_sub(j.downloaded) as f64 / rate).ceil() as u64
                )
            })
            .unwrap_or("—".into())
    } else {
        "—".into()
    };
    let size = format!(
        "{} / {}",
        bytes(j.downloaded),
        j.total.map(bytes).unwrap_or_else(|| "Unknown".into())
    );
    let mut actions = row().w_full().items_center().gap(10.);
    match j.status {
        Status::Downloading | Status::Queued => {
            actions = actions.child(button("Ⅱ  Pause", true, move |s| s.pause(&id)).grow(1.))
        }
        Status::Paused | Status::Failed => {
            actions = actions.child(
                button(
                    if j.status == Status::Failed {
                        "↻  Retry"
                    } else {
                        "▶  Resume"
                    },
                    true,
                    move |s| s.resume(&id),
                )
                .grow(1.),
            )
        }
        _ => actions = actions.child(label(j.status.label(), 14., 750., INK).grow(1.)),
    }
    actions = actions
        .child(button("Reveal in Finder", false, move |s| s.reveal(&id2)).grow(1.))
        .child(
            button(
                if s.details {
                    "Details ▴"
                } else {
                    "Details ▾"
                },
                false,
                |s| s.details = !s.details,
            )
            .grow(1.),
        );
    let mut out = col()
        .grow(1.)
        .min_w(0.)
        .min_h(0.)
        .padding(18.)
        .gap(11.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            row()
                .items_center()
                .gap(12.)
                .child(icon(&file_ext(j), 64.))
                .child(
                    col()
                        .grow(1.)
                        .min_w(0.)
                        .gap(3.)
                        .child(label(j.name(), 28., 850., INK).truncate())
                        .child(label(j.host(), 14., 550., MUTED).truncate()),
                ),
        )
        .child(bold_rule())
        .child(
            row()
                .items_end()
                .gap(14.)
                .child(
                    text(pct)
                        .font(
                            TextStyle::new(83., 850.)
                                .features("'tnum' 1")
                                .tracking(-0.3),
                        )
                        .color(c(INK)),
                )
                .child(
                    col()
                        .grow(1.)
                        .min_w(0.)
                        .padding(7.)
                        .child(label(size.clone(), 16., 650., MUTED).truncate()),
                ),
        )
        .child(label("Downloaded bytes", 15., 800., INK))
        .child(blocks(j))
        .child(rule())
        .child(
            row()
                .items_center()
                .gap(10.)
                .child(metric(speed, "Download speed"))
                .child(el().w(1.).h(43.).fill(c(INK)))
                .child(metric(eta, "remaining"))
                .child(el().w(1.).h(43.).fill(c(INK)))
                .child(metric(size, "downloaded / total")),
        )
        .child(rule())
        .child(
            row()
                .items_center()
                .gap(6.)
                .child(label("Speed history", 15., 800., INK))
                .child(meta(if samples.is_empty() {
                    "No samples yet".into()
                } else {
                    format!("({} sec)", samples.len())
                }))
                .child(space())
                .child(meta(if samples.is_empty() {
                    "—".into()
                } else {
                    format!("avg {}/s", bytes(avg as u64))
                })),
        )
        .child(spark(samples))
        .child(rule())
        .child(actions);
    if !j.error.is_empty() {
        out = out.child(label(&j.error, 12., 600., RED).wrap());
    }
    if s.details {
        out = out.child(
            col()
                .gap(7.)
                .padding(10.)
                .border(1., c(BORDER))
                .radius(6.)
                .child(meta(format!("Destination: {}", j.destination.display())))
                .child(meta(format!("Status: {}", j.status.label())))
                .child(meta(if j.batch.is_empty() {
                    "No batch label".into()
                } else {
                    format!("Batch: {}", j.batch)
                }))
                .child(
                    row()
                        .items_center()
                        .gap(8.)
                        .child(meta("Priority"))
                        .child(space())
                        .child(button("Low", j.priority == 0, {
                            let id = j.id.clone();
                            move |s| s.set_priority(&id, 0)
                        }))
                        .child(button("Normal", j.priority == 1, {
                            let id = j.id.clone();
                            move |s| s.set_priority(&id, 1)
                        }))
                        .child(button("High", j.priority == 2, {
                            let id = j.id.clone();
                            move |s| s.set_priority(&id, 2)
                        })),
                )
                .child(meta("Source URL query is kept private."))
                .child(
                    if !matches!(
                        j.status,
                        Status::Completed | Status::Cancelled | Status::Pausing
                    ) {
                        button("Cancel transfer", false, move |s| s.cancel(&id3))
                    } else {
                        el()
                    },
                )
                .child(if j.status == Status::Queued {
                    button("Pause queued transfer", false, move |s| s.pause(&choice))
                } else {
                    el()
                }),
        )
    }
    out
}
fn settings(s: &State) -> El {
    col()
        .grow(1.)
        .min_w(0.)
        .padding(18.)
        .gap(15.)
        .child(label("Settings", 28., 850., INK))
        .child(bold_rule())
        .child(label("Default destination", 14., 750., INK))
        .child(input(
            &s.destination,
            "destination",
            "Absolute folder path",
            |s| &mut s.destination,
        ))
        .child(rule())
        .child(
            row()
                .items_center()
                .gap(9.)
                .child(label("Concurrent downloads", 14., 650., INK))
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
        .child(
            row()
                .items_center()
                .gap(9.)
                .child(label("Connections per file", 14., 650., INK))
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
        .child(meta("Verified ranges only. One active file per origin."))
        .child(button("Save", true, |s| {
            if s.save() {
                s.message = "Settings saved".into()
            }
        }))
}
fn halftone() -> El {
    canvas_with(|sz, _| {
        let w = sz[0];
        let h = sz[1];
        let mut shape = Shape::new().fill(
            vec![[w * 0.28, 0.], [w, 0.], [w - 14., h], [w * 0.14, h]],
            c(YELLOW),
        );
        for i in 0..38 {
            for k in 0..3 {
                let x = 10. + i as f32 * (w - 32.) / 38.;
                let y = 3. + k as f32 * (h - 6.) / 2.;
                let r = 0.7 + 2.0 * (i as f32 / 38.).min(1.);
                shape = shape.fill(
                    (0..9)
                        .map(|j| {
                            let a = j as f32 * std::f32::consts::TAU / 9.;
                            [x + r * a.cos(), y + r * a.sin()]
                        })
                        .collect::<Vec<_>>(),
                    c(INK),
                );
            }
        }
        shape
    })
    .grow(1.)
    .h(20.)
}
pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let active = s
        .jobs
        .iter()
        .filter(|j| matches!(j.status, Status::Downloading | Status::Pausing))
        .count();
    let waiting = s.jobs.iter().filter(|j| j.status == Status::Queued).count();
    let paused = s
        .jobs
        .iter()
        .filter(|j| matches!(j.status, Status::Paused | Status::Failed))
        .count();
    let top = row()
        .h(49.)
        .w_full()
        .px(13.)
        .items_center()
        .gap(9.)
        .child(el().w(70.))
        .child(el().w(1.).h(25.).fill(c(INK)))
        .child(el().size(31., 31.).pixels(&s.logo))
        .child(label("BAM", 23., 900., INK))
        .child(space())
        .child(button("+ Add  ⌘N", true, |s| s.open_add()))
        .child(
            button("Ⅱ", false, State::pause_all)
                .label("Pause all transfers")
                .disabled(active + waiting == 0),
        )
        .child(
            button("▶", false, State::resume_all)
                .label("Resume all paused transfers")
                .disabled(paused == 0),
        )
        .child(
            button("⚙", false, |s| {
                s.show_add = false;
                s.tab = if s.tab == 3 { 0 } else { 3 };
            })
            .label("Settings"),
        );
    let mut left = col()
        .w(305.)
        .min_h(0.)
        .padding(12.)
        .gap(10.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    if !s.jobs.is_empty() {
        left = left
            .child(
                input(&s.query, "search", "Search files, hosts, batches…", |s| {
                    &mut s.query
                })
                .h(33.),
            )
            .child(
                row()
                    .gap(5.)
                    .child(
                        button("Status", s.grouping == 0, |s| {
                            s.grouping = 0;
                            s.collapsed.clear()
                        })
                        .grow(1.),
                    )
                    .child(
                        button("Type", s.grouping == 1, |s| {
                            s.grouping = 1;
                            s.collapsed.clear()
                        })
                        .grow(1.),
                    )
                    .child(
                        button("Batch", s.grouping == 2, |s| {
                            s.grouping = 2;
                            s.collapsed.clear()
                        })
                        .grow(1.),
                    ),
            );
        let jobs: Vec<_> = s.jobs.iter().filter(|j| s.matches_query(j)).collect();
        if jobs.is_empty() {
            left = left.child(meta("No matching downloads"))
        } else if s.grouping == 0 {
            for (title, items) in [
                (
                    "Active",
                    jobs.iter()
                        .copied()
                        .filter(|j| matches!(j.status, Status::Downloading | Status::Pausing))
                        .collect::<Vec<_>>(),
                ),
                (
                    "Waiting",
                    jobs.iter()
                        .copied()
                        .filter(|j| j.status == Status::Queued)
                        .collect(),
                ),
                (
                    "Paused & failed",
                    jobs.iter()
                        .copied()
                        .filter(|j| matches!(j.status, Status::Paused | Status::Failed))
                        .collect(),
                ),
                (
                    "Recent",
                    jobs.iter()
                        .copied()
                        .filter(|j| matches!(j.status, Status::Completed | Status::Cancelled))
                        .collect(),
                ),
            ] {
                if !items.is_empty() {
                    left = left.child(group(title, items, s));
                }
            }
        } else {
            let mut groups = std::collections::BTreeMap::<String, Vec<&Job>>::new();
            for j in jobs {
                let title = if s.grouping == 1 {
                    Kind::from_extension(&file_ext(j)).title().to_owned()
                } else if j.batch.is_empty() {
                    "No batch".into()
                } else {
                    j.batch.clone()
                };
                groups.entry(title).or_default().push(j)
            }
            for (title, items) in groups {
                left = left.child(group(&title, items, s));
            }
        }
    } else {
        left = left
            .child(label("Transfers", 17., 800., INK))
            .child(bold_rule())
            .child(meta("Your downloads will appear here."));
    }
    let selected = s
        .selected
        .as_ref()
        .and_then(|id| s.jobs.iter().find(|j| &j.id == id && s.matches_query(j)))
        .or_else(|| s.jobs.iter().find(|j| s.matches_query(j)));
    let right = if s.show_add {
        composer(s)
    } else if s.tab == 3 {
        settings(s)
    } else if let Some(j) = selected {
        inspector(s, j)
    } else if !s.jobs.is_empty() {
        col()
            .grow(1.)
            .center()
            .child(label("No matching downloads", 20., 750., INK))
            .child(meta("Try a different search."))
    } else {
        col()
            .grow(1.)
            .center()
            .gap(7.)
            .padding(24.)
            .child(el().size(215., 215.).pixels(&s.empty_art))
            .child(label("Nothing flying yet.", 26., 850., INK))
            .child(label(
                "Paste download links (⌘V) or use + Add.",
                13.,
                500.,
                MUTED,
            ))
    };
    let mut root = col()
        .on_paste(|s: &mut State, links, tx| {
            if s.paste_links(links) {
                tx.focus("url", false);
            }
        })
        .w_full()
        .h_full()
        .fill(c(PAPER))
        .child(top)
        .child(rule())
        .child(
            row()
                .grow(1.)
                .min_h(0.)
                .child(left)
                .child(el().w(1.).h_full().fill(c(INK)))
                .child(right),
        );
    if !s.message.is_empty() {
        root = root.child(
            label(
                &s.message,
                12.,
                650.,
                if s.message.ends_with("added") {
                    INK
                } else {
                    RED
                },
            )
            .wrap()
            .padding(6.),
        );
    }
    root.child(rule()).child(
        row()
            .h(36.)
            .px(13.)
            .items_center()
            .gap(13.)
            .child(label(
                format!("{active} active · {waiting} waiting · {paused} paused"),
                12.,
                800.,
                INK,
            ))
            .child(halftone())
            .child(meta(if s.demo {
                "Preview data"
            } else {
                "Paste links · ⌘V"
            })),
    )
}
