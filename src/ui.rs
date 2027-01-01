use crate::queue::{Job, State, Status, bytes};
use rune::{
    Color, Cx, El, ScrollSpec, Shape, TextStyle, canvas_with, col, el, row, text, text_input,
};
const PAPER: u32 = 0xf7f1dc;
const INK: u32 = 0x171511;
const YELLOW: u32 = 0xffd900;
const MUTED: u32 = 0x5c584e;
const BORDER: u32 = 0x99917e;
const RED: u32 = 0xa8322d;
const GREEN: u32 = 0x355b38;
const BLUE: u32 = 0x305c83;
const AMBER: u32 = 0x79530d;
fn state_color(status: Status) -> u32 {
    match status {
        Status::Downloading => BLUE,
        Status::Paused | Status::Pausing | Status::Cancelling => AMBER,
        Status::Failed => RED,
        Status::Completed => GREEN,
        Status::Queued | Status::Cancelled => MUTED,
    }
}
fn state_note(status: Status) -> &'static str {
    match status {
        Status::Downloading => "Receiving data or finalizing the file.",
        Status::Pausing => "Finishing the current I/O before pausing.",
        Status::Cancelling => "Stopping the transfer before removing partial files.",
        Status::Paused => "Resume when ready. Verified partial ranges are retained.",
        Status::Queued => "Waiting for an available download slot.",
        Status::Failed => "Retry to resume safely; your existing files are kept.",
        Status::Completed => "Saved to your destination.",
        Status::Cancelled => "Transfer cancelled; partial data removed.",
    }
}
thread_local! { static DARK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
pub(crate) fn palette_dark() -> bool {
    DARK.with(std::cell::Cell::get)
}
const PRIMARY_FOREGROUND: u32 = 0x13110c;
fn c(n: u32) -> Color {
    let value = if palette_dark() {
        match n {
            PAPER => 0x201e1b,
            INK => 0xf6eddb,
            MUTED => 0xbeb6a5,
            BORDER => 0x6e6558,
            RED => 0xf48b86,
            GREEN => 0x96cfa1,
            BLUE => 0x91bbef,
            AMBER => 0xf0c373,
            YELLOW => 0xffd900,
            0xffe65a => 0xffe67b,
            0xffe77a => 0x554526,
            0xede5cc => 0x39342b,
            0xf2e5b9 => 0x443a27,
            0xfffaea => 0x2d2923,
            0xe4deca => 0x3d3830,
            _ => n,
        }
    } else {
        n
    };
    Color::srgb(value)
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
        .child(label(
            s,
            13.,
            750.,
            if primary { PRIMARY_FOREGROUND } else { INK },
        ))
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
        .min_h(33.)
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
fn priority_title(p: u8) -> &'static str {
    match p {
        0 => "Low",
        2 => "High",
        _ => "Normal",
    }
}
fn priority_menu(j: &Job) -> rune::PopupMenu {
    rune::PopupMenu::new()
        .item(rune::PopupItem::new("priority-high", "High").checked(j.priority == 2))
        .item(rune::PopupItem::new("priority-normal", "Normal").checked(j.priority == 1))
        .item(rune::PopupItem::new("priority-low", "Low").checked(j.priority == 0))
}
fn connections_menu(j: &Job) -> rune::PopupMenu {
    rune::PopupMenu::new()
        .item(
            rune::PopupItem::new("connections-default", "Use default")
                .checked(j.connections.is_none()),
        )
        .item(
            rune::PopupItem::new("connections-1", "1 connection").checked(j.connections == Some(1)),
        )
        .item(
            rune::PopupItem::new("connections-2", "2 connections")
                .checked(j.connections == Some(2)),
        )
        .item(
            rune::PopupItem::new("connections-4", "4 connections")
                .checked(j.connections == Some(4)),
        )
}
fn can_change_connections(j: &Job) -> bool {
    matches!(j.status, Status::Queued | Status::Paused | Status::Failed)
        && url::Url::parse(&j.url).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
}
fn file_menu(j: &Job) -> rune::PopupMenu {
    use rune::{PopupItem, PopupMenu};
    let mut menu = PopupMenu::new();
    match j.status {
        Status::Downloading | Status::Queued => {
            menu = menu.item(PopupItem::new("pause", "Pause transfer"))
        }
        Status::Paused => menu = menu.item(PopupItem::new("resume", "Resume transfer")),
        Status::Failed => menu = menu.item(PopupItem::new("resume", "Retry transfer")),
        _ => {}
    }
    menu = menu
        .item(PopupItem::new("reveal", "Reveal in Finder"))
        .item(PopupItem::new("details", "Download settings"));
    if !matches!(j.status, Status::Completed | Status::Cancelled) {
        menu = menu
            .separator()
            .submenu("Priority", priority_menu(j))
            .submenu_enabled(
                "Connections for next start",
                connections_menu(j),
                can_change_connections(j),
            );
    }
    if matches!(
        j.status,
        Status::Downloading | Status::Queued | Status::Paused | Status::Failed
    ) {
        menu = menu
            .separator()
            .item(PopupItem::new("cancel", "Cancel transfer"));
    }
    menu.separator()
        .item(PopupItem::new("remove", "Remove download…"))
}
fn file_action(s: &mut State, id: &str, action: &str) {
    match action {
        "pause" => s.pause(id),
        "resume" => s.resume(id),
        "cancel" => s.cancel(id),
        "remove" => s.request_remove(id),
        "reveal" => s.reveal(id),
        "details" => {
            s.selected = Some(id.into());
            s.remove_target = None;
            s.details = true;
            s.tab = 0;
            s.show_add = false;
        }
        "priority-high" => s.set_priority(id, 2),
        "priority-normal" => s.set_priority(id, 1),
        "priority-low" => s.set_priority(id, 0),
        "connections-default" => s.set_connections(id, None),
        "connections-1" => s.set_connections(id, Some(1)),
        "connections-2" => s.set_connections(id, Some(2)),
        "connections-4" => s.set_connections(id, Some(4)),
        _ => {}
    }
}
fn setting_picker(
    title: String,
    key: String,
    job_id: String,
    menu: fn(&Job) -> rune::PopupMenu,
    enabled: bool,
) -> El {
    let anchor = key.clone();
    row()
        .key(key)
        .h(32.)
        .min_h(32.)
        .px(10.)
        .items_center()
        .center()
        .gap(7.)
        .radius(6.)
        .border(1., c(BORDER))
        .hover_fill(c(0xede5cc))
        .role("button")
        .focusable(true)
        .disabled(!enabled)
        .child(label(title, 12., 750., INK))
        .child(label("▾", 12., 700., MUTED))
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            let Some(j) = s.jobs.iter().find(|j| j.id == job_id) else {
                return;
            };
            let id = job_id.clone();
            tx.popup_menu(menu(j), anchor.clone(), move |s: &mut State, picked, _| {
                if let Some(action) = picked {
                    file_action(s, &id, action);
                }
            });
        })
}
fn receipt(j: &Job, selected: bool) -> El {
    let id = j.id.clone();
    let menu_id = id.clone();
    let active = matches!(
        j.status,
        Status::Downloading | Status::Pausing | Status::Cancelling | Status::Paused
    );
    let status = match j.status {
        Status::Downloading if j.total.is_some_and(|t| t > 0 && j.downloaded >= t) => {
            "Finishing".into()
        }
        Status::Downloading if j.speed > 0. => format!("{}/s", bytes(j.speed as u64)),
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
        .key(format!("download-{}", j.id))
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
                        11.,
                        750.,
                        state_color(j.status),
                    )
                    .truncate(),
                ),
        )
        .role("button")
        .focusable(true)
        .on_secondary_press(move |s: &mut State, press, tx: &mut rune::Tx| {
            let Some(j) = s.jobs.iter().find(|j| j.id == menu_id) else {
                return;
            };
            let id = menu_id.clone();
            tx.popup_menu(file_menu(j), press, move |s: &mut State, picked, _| {
                if let Some(action) = picked {
                    file_action(s, &id, action);
                }
            });
        })
        .on_press(move |s: &mut State| {
            s.selected = Some(id.clone());
            s.remove_target = None;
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
fn torrent_composer(s: &State) -> El {
    let choose_file = row()
        .h(37.)
        .min_h(37.)
        .px(12.)
        .center()
        .radius(6.)
        .border(1., c(BORDER))
        .hover_fill(c(0xede5cc))
        .child(label("Choose .torrent…", 13., 700., INK))
        .role("button")
        .focusable(true)
        .on_press(|_: &mut State, tx: &mut rune::Tx| {
            let options = rune::FileDialogOptions {
                title: "Select a local torrent".into(),
                ..Default::default()
            }
            .filter("Torrent metadata", &["torrent"]);
            tx.open_file(options, |s: &mut State, result, _| {
                if let Ok(Some(path)) = result {
                    s.select_torrent(path);
                }
            });
        });
    let choose_dir = row()
        .h(37.)
        .min_h(37.)
        .px(12.)
        .center()
        .radius(6.)
        .border(1., c(BORDER))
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
    let mut body=col().grow(1.).min_w(0.).min_h(0.).padding(18.).gap(11.).scroll(ScrollSpec{stick_bottom:false})
        .child(row().items_center().gap(8.).child(label("Direct peer torrent",27.,850.,INK)).child(space())
            .child(button("Back to links",false,|s|s.torrent_mode=false)))
        .child(bold_rule())
        .child(label("Beta · single-file v1 torrent",14.,800.,INK))
        .child(label("Choose an existing .torrent and enter a trusted complete seeder's numeric address. No tracker, DHT, magnets, peer discovery or uploads.",12.,550.,MUTED).wrap())
        .child(row().items_center().gap(8.)
            .child(label(s.torrent_file.as_ref().and_then(|(p,_)|p.file_name()).and_then(|n|n.to_str()).unwrap_or("No torrent selected"),13.,700.,INK).grow(1.).truncate())
            .child(choose_file));
    if let Some((_, meta)) = &s.torrent_file {
        body = body
            .child(label(
                format!(
                    "{} · {} piece hashes in metadata",
                    bytes(meta.total),
                    meta.piece_count()
                ),
                12.,
                600.,
                MUTED,
            ))
            .child(label("Filename", 13., 750., INK))
            .child(input(
                &s.torrent_name,
                "torrent-name",
                "Output filename",
                |s| &mut s.torrent_name,
            ));
    }
    body=body.child(label("Trusted seeder address",13.,750.,INK))
        .child(input(&s.torrent_peer,"torrent-peer","192.0.2.10:6881",|s|&mut s.torrent_peer))
        .child(label("Destination",13.,750.,INK))
        .child(row().items_center().gap(8.).child(input(&s.compose_dest,"torrent-destination","Existing absolute folder",|s|&mut s.compose_dest).grow(1.)).child(choose_dir))
        .child(label("Direct TCP exposes your network address to the seeder. Piece integrity does not authenticate the publisher.",12.,600.,MUTED).wrap());
    let valid = s.torrent_file.is_some()
        && crate::torrent::parse_peer(&s.torrent_peer.text).is_ok()
        && crate::batch_suggestion::validate_name(&s.torrent_name.text).is_ok();
    col()
        .grow(1.)
        .min_w(0.)
        .min_h(0.)
        .child(body)
        .child(rule())
        .child(col().padding(10.).child(if valid {
            button("Enqueue direct-peer download", true, State::add_torrent)
        } else {
            el().h(35.)
                .center()
                .radius(6.)
                .fill(c(0xe4deca))
                .child(label("Choose a torrent and trusted peer", 13., 650., MUTED))
        }))
}
fn composer(s: &State) -> El {
    if s.torrent_mode {
        return torrent_composer(s);
    }
    let p = s.batch_preview();
    let count = p.urls.len();
    let mirror_valid = if s.mirror_mode {
        crate::mirrors::MirrorSet::parse(&s.url.text, &s.mirror_sha.text)
            .ok()
            .map(|m| m.len())
    } else {
        None
    };
    let valid = count > 0
        && p.invalid == 0
        && p.duplicates == 0
        && !p.overflow
        && (!s.mirror_mode || mirror_valid.is_some());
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
        .padding(18.)
        .gap(9.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            row()
                .items_center()
                .gap(7.)
                .child(label(
                    if s.mirror_mode {
                        "Verified mirror set"
                    } else {
                        "Add downloads"
                    },
                    27.,
                    850.,
                    INK,
                ))
                .child(space())
                .child(button(
                    if s.mirror_mode {
                        "Separate files"
                    } else {
                        "Mirrors"
                    },
                    s.mirror_mode,
                    |s| {
                        s.mirror_mode = !s.mirror_mode;
                        s.review_files = false;
                        s.editing_file = None;
                    },
                ))
                .child(button("Torrent", false, |s| {
                    s.torrent_mode = true;
                    s.mirror_mode = false;
                    s.review_files = false;
                }))
                .child(button("Cancel", false, |s| s.show_add = false)),
        )
        .child(bold_rule())
        .child(label("Download links", 14., 750., INK))
        .child(meta(if s.mirror_mode {
            "Two to eight HTTP(S) URLs for the same file."
        } else {
            "Paste one HTTP(S) or anonymous FTP(S) file link per line."
        }))
        .child(
            text_input(&s.url, TextStyle::new(12., 500.).mono())
                .key("url")
                .placeholder("https://example.com/file.zip", c(MUTED))
                .return_inserts_newline(true)
                .on_edit(|s: &mut State| &mut s.url)
                .h(93.)
                .min_h(93.)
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
    if s.mirror_mode {
        area = area.child(label("Trusted SHA-256",14.,750.,INK))
            .child(input(&s.mirror_sha,"mirror-sha","64 hexadecimal characters",|s| &mut s.mirror_sha))
            .child(label("Mirrors are tried sequentially. BAM publishes only a matching digest; it never mixes bytes between origins.",12.,550.,MUTED).wrap());
    }
    if p.urls.iter().any(|u| u.scheme() == "ftp") {
        area = area.child(
            label(
                "Plain FTP is unencrypted; use only trusted public files.",
                12.,
                750.,
                RED,
            )
            .wrap(),
        );
    }
    if s.review_files {
        area = col()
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
                    .child(label(format!("Review {count} files"), 27., 850., INK))
                    .child(space())
                    .child(button("Back to links", false, |s| {
                        s.review_files = false;
                        s.editing_file = None;
                    })),
            )
            .child(bold_rule())
            .child(
                label(
                    "Edit any filename or choose an existing folder for that file.",
                    12.,
                    550.,
                    MUTED,
                )
                .wrap(),
            );
    }
    let mut secondary = row().items_center().gap(8.);
    if s.mirror_mode {
        secondary = secondary.child(
            label(
                if mirror_valid.is_some() {
                    "One output · trusted digest ready"
                } else {
                    "One output · trusted digest required"
                },
                12.,
                750.,
                MUTED,
            )
            .grow(1.),
        );
    } else if let Some(suggestion) = crate::batch_suggestion::suggest_folder(&p.urls) {
        let choice = suggestion.clone();
        let selected = s.batch_folder.as_ref() == Some(&suggestion);
        secondary = secondary
            .child(
                label(
                    if selected {
                        format!("Folder: {suggestion}")
                    } else {
                        format!("Suggested: {suggestion}")
                    },
                    12.,
                    750.,
                    INK,
                )
                .grow(1.)
                .truncate(),
            )
            .child(button(
                if selected { "Clear" } else { "Use folder" },
                selected,
                move |s| {
                    s.batch_folder = if s.batch_folder.as_ref() == Some(&choice) {
                        None
                    } else {
                        Some(choice.clone())
                    };
                },
            ));
    } else if let Some(folder) = &s.batch_folder {
        secondary = secondary
            .child(
                label(format!("Folder: {folder}"), 12., 750., INK)
                    .grow(1.)
                    .truncate(),
            )
            .child(button("Clear", false, |s| s.batch_folder = None));
    } else {
        secondary = secondary.child(space());
    }
    if count > 0 && !s.review_files && !s.mirror_mode {
        secondary = secondary.child(button("Review files →", false, |s| {
            s.review_files = true;
        }));
    }
    if s.review_files {
        for (index, url) in p.urls.iter().enumerate() {
            let raw = url.as_str().to_owned();
            let default_name = State::default_file_name(url);
            let draft = s.file_drafts.get(&raw);
            let name = draft
                .map(|d| d.name.text.clone())
                .unwrap_or_else(|| default_name.clone());
            let base = if let Some(folder) = &s.batch_folder {
                std::path::PathBuf::from(&s.compose_dest.text)
                    .join(folder)
                    .display()
                    .to_string()
            } else {
                s.compose_dest.text.clone()
            };
            let destination = draft
                .map(|d| d.directory.text.trim())
                .filter(|d| !d.is_empty())
                .map(str::to_owned)
                .unwrap_or(base);
            let active = s.editing_file.as_ref() == Some(&raw);
            let edit_url = raw.clone();
            area = area.child(
                row()
                    .min_h(42.)
                    .items_center()
                    .gap(8.)
                    .child(icon(
                        &std::path::Path::new(&name)
                            .extension()
                            .and_then(|s| s.to_str())
                            .unwrap_or("")
                            .to_owned(),
                        31.,
                    ))
                    .child(
                        col()
                            .grow(1.)
                            .min_w(0.)
                            .gap(3.)
                            .child(label(name, 13., 800., INK).truncate())
                            .child(meta(destination)),
                    )
                    .child(button(
                        if active { "Done" } else { "Edit" },
                        active,
                        move |s| {
                            if s.editing_file.as_ref() == Some(&edit_url) {
                                s.editing_file = None;
                            } else {
                                s.edit_file(edit_url.clone(), &default_name);
                            }
                        },
                    )),
            );
            if active {
                if let Some(draft) = draft {
                    let name_url = raw.clone();
                    let dest_url = raw.clone();
                    let pick_url = raw.clone();
                    let clear_url = raw.clone();
                    let pick = row()
                        .h(37.)
                        .min_h(37.)
                        .px(10.)
                        .center()
                        .border(1., c(BORDER))
                        .radius(6.)
                        .hover_fill(c(0xede5cc))
                        .child(label("Choose…", 13., 700., INK))
                        .role("button")
                        .focusable(true)
                        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                            let directory = s
                                .file_drafts
                                .get(&pick_url)
                                .map(|d| d.directory.text.trim())
                                .filter(|v| !v.is_empty())
                                .map(std::path::PathBuf::from)
                                .unwrap_or_else(|| std::path::PathBuf::from(&s.compose_dest.text));
                            let key = pick_url.clone();
                            tx.open_folder(
                                rune::FileDialogOptions {
                                    title: "File destination".into(),
                                    directory: Some(directory),
                                    ..Default::default()
                                },
                                move |s: &mut State, result, _| {
                                    if let (Ok(Some(path)), Some(d)) =
                                        (result, s.file_drafts.get_mut(&key))
                                    {
                                        d.directory =
                                            rune::TextEdit::new(path.to_string_lossy().as_ref());
                                    }
                                },
                            );
                        });
                    area = area.child(
                        col()
                            .gap(7.)
                            .padding(10.)
                            .border(1., c(BORDER))
                            .radius(6.)
                            .child(label("Filename", 12., 750., INK))
                            .child(input(
                                &draft.name,
                                &format!("file-name-{index}"),
                                "Filename",
                                move |s| {
                                    &mut s
                                        .file_drafts
                                        .get_mut(&name_url)
                                        .expect("visible draft")
                                        .name
                                },
                            ))
                            .child(label("Destination override (optional)", 12., 750., INK))
                            .child(
                                row()
                                    .items_center()
                                    .gap(7.)
                                    .child(
                                        input(
                                            &draft.directory,
                                            &format!("file-dest-{index}"),
                                            "Use batch folder",
                                            move |s| {
                                                &mut s
                                                    .file_drafts
                                                    .get_mut(&dest_url)
                                                    .expect("visible draft")
                                                    .directory
                                            },
                                        )
                                        .grow(1.),
                                    )
                                    .child(pick),
                            )
                            .child(button("Use batch destination", false, move |s| {
                                if let Some(d) = s.file_drafts.get_mut(&clear_url) {
                                    d.directory = rune::TextEdit::new("");
                                }
                            })),
                    );
                }
            }
            area = area.child(rule());
        }
    }
    let footer = if valid {
        button(
            &if s.mirror_mode {
                "Enqueue verified file".into()
            } else {
                format!(
                    "Enqueue {count} download{}",
                    if count == 1 { "" } else { "s" }
                )
            },
            true,
            State::add,
        )
    } else {
        el().h(35.)
            .center()
            .radius(6.)
            .fill(c(0xe4deca))
            .child(label("Review links to enqueue", 13., 650., MUTED))
    };
    col()
        .grow(1.)
        .min_w(0.)
        .min_h(0.)
        .child(area.min_h(0.))
        .child(rule())
        .child(col().padding(10.).gap(7.).child(secondary).child(footer))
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
    let ink = c(INK);
    let yellow = c(YELLOW);
    canvas_with(move |sz, _| {
        let w = sz[0].max(4.);
        let h = sz[1].max(6.);
        let mut shape =
            Shape::new().stroke(vec![[2., 2.], [2., h - 2.], [w - 2., h - 2.]], 1., ink);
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
            shape = shape.fill(area, yellow).stroke(xy, 2.4, ink);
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
fn download_settings(s: &State, j: &Job) -> El {
    let id = j.id.clone();
    let live = !matches!(j.status, Status::Completed | Status::Cancelled);
    let mut body = col()
        .grow(1.)
        .min_w(0.)
        .min_h(0.)
        .padding(18.)
        .gap(15.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            row()
                .items_center()
                .gap(8.)
                .child(label("Download settings", 27., 850., INK))
                .child(space())
                .child(button("Back to transfer", false, |s| s.details = false)),
        )
        .child(bold_rule())
        .child(
            row()
                .items_center()
                .gap(12.)
                .child(icon(&file_ext(j), 48.))
                .child(
                    col()
                        .grow(1.)
                        .min_w(0.)
                        .gap(3.)
                        .child(label(j.name(), 19., 800., INK).truncate())
                        .child(label(j.status.label(), 13., 750., state_color(j.status))),
                ),
        )
        .child(rule())
        .child(
            row()
                .items_center()
                .gap(12.)
                .child(
                    col()
                        .grow(1.)
                        .min_w(0.)
                        .gap(4.)
                        .child(label("Queue priority", 15., 800., INK))
                        .child(
                            label(
                                "Higher priority goes first when a slot opens.",
                                12.,
                                500.,
                                MUTED,
                            )
                            .wrap(),
                        ),
                )
                .child(setting_picker(
                    priority_title(j.priority).into(),
                    format!("priority-{}", j.id),
                    j.id.clone(),
                    priority_menu,
                    live,
                )),
        )
        .child(
            row()
                .items_center()
                .gap(12.)
                .child(
                    col()
                        .grow(1.)
                        .min_w(0.)
                        .gap(4.)
                        .child(label("Connections per file", 15., 800., INK))
                        .child(
                            label(
                                if can_change_connections(j) {
                                    "Changes apply on the next start; verified ranges only."
                                } else {
                                    "Not editable during an active or unsupported transfer."
                                },
                                12.,
                                500.,
                                MUTED,
                            )
                            .wrap(),
                        ),
                )
                .child(setting_picker(
                    j.connections
                        .map(|n| format!("{n} connections"))
                        .unwrap_or_else(|| format!("Default ({})", s.segments)),
                    format!("connections-{}", j.id),
                    j.id.clone(),
                    connections_menu,
                    can_change_connections(j),
                )),
        )
        .child(rule())
        .child(label("Destination", 14., 750., INK))
        .child(label(j.destination.display().to_string(), 13., 550., MUTED).wrap())
        .child(label("Batch", 14., 750., INK))
        .child(
            label(
                if j.batch.is_empty() {
                    "No batch label"
                } else {
                    &j.batch
                },
                13.,
                550.,
                MUTED,
            )
            .wrap(),
        )
        .child(label("Source host", 14., 750., INK))
        .child(label(j.host(), 13., 550., MUTED).wrap())
        .child(meta("Source URL query is kept private."));
    if matches!(
        j.status,
        Status::Queued | Status::Paused | Status::Failed | Status::Downloading
    ) {
        body = body
            .child(rule())
            .child(button("Cancel transfer", false, move |s| s.cancel(&id)));
    }
    let remove_id = j.id.clone();
    body = body
        .child(rule())
        .child(button("Remove download…", false, move |s| {
            s.request_remove(&remove_id)
        }));
    body
}
fn removal_confirmation(s: &State, j: &Job) -> El {
    let busy = s.remove_is_busy(&j.id)
        || matches!(
            j.status,
            Status::Downloading | Status::Pausing | Status::Cancelling
        );
    let verified = j.status == Status::Completed
        && j.identity
            .as_ref()
            .is_some_and(|identity| identity.verify(&j.destination).is_ok());
    let pause_id = j.id.clone();
    let mut out=col().grow(1.).min_w(0.).min_h(0.).padding(22.).gap(14.).scroll(ScrollSpec {stick_bottom:false})
        .child(row().items_center().gap(8.).child(label("Remove download?",27.,850.,INK)).child(space()).child(button("Cancel",false,|s|s.remove_target=None).disabled(s.trashing)))
        .child(bold_rule())
        .child(row().items_center().gap(12.).child(icon(&file_ext(j),50.))
            .child(col().grow(1.).min_w(0.).gap(4.).child(label(j.name(),19.,800.,INK).truncate())
                .child(label(j.status.label(),13.,750.,state_color(j.status)))))
        .child(rule())
        .child(label("Choose what to keep",16.,800.,INK))
        .child(label("Remove from BAM only",14.,800.,INK))
        .child(label("Removes the queue or history entry. Your completed file and any partial data remain on disk.",12.,550.,MUTED).wrap())
        .child(if busy {el().h(35.).center().radius(6.).fill(c(0xe4deca)).child(label("Wait for transfer to stop",13.,650.,MUTED))} else {button("Remove from BAM",false,|s|s.remove_download(false))})
        .child(rule())
        .child(label("Remove with file",14.,800.,INK))
        .child(label(if verified {"Moves the original verified completed file to macOS Trash, then removes its entry. You can recover the file manually from Trash."} else {"Missing, old, partial or replaced files are not eligible for Trash. To discard an incomplete transfer's BAM partial data, cancel that transfer before removing its list entry."},12.,550.,MUTED).wrap())
        .child(if busy||!verified {el().h(35.).center().radius(6.).fill(c(0xe4deca)).child(label("Move file to Trash & remove · unavailable",13.,650.,MUTED))} else {button("Move file to Trash & remove",false,|s|s.remove_download(true))});
    if busy {
        out = out.child(rule()).child(
            label(
                "Stop active work before removing this download.",
                12.,
                750.,
                AMBER,
            )
            .wrap(),
        );
        if matches!(j.status, Status::Downloading | Status::Queued) {
            out = out.child(button("Pause transfer", true, move |s| s.pause(&pause_id)));
        }
    }
    out
}
fn inspector(s: &State, j: &Job) -> El {
    if s.details {
        return download_settings(s, j);
    }
    let pct = percent(j).map(|p| format!("{p}%")).unwrap_or("—".into());
    let id = j.id.clone();
    let id2 = id.clone();
    let samples = s.job_history.get(&j.id).cloned().unwrap_or_default();
    let avg = if samples.is_empty() {
        0.
    } else {
        samples.iter().sum::<f64>() / samples.len() as f64
    };
    let rate = samples.last().copied().unwrap_or(j.speed);
    let speed = if j.status == Status::Downloading && rate > 0. {
        format!("{}/s", bytes(rate as u64))
    } else if j.status == Status::Downloading {
        "Starting".into()
    } else {
        "Not active".into()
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
    } else if j.status == Status::Completed {
        "Done".into()
    } else if j.status == Status::Downloading {
        "Estimating".into()
    } else {
        "Not running".into()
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
        _ => {}
    }
    actions = actions
        .child(button("Reveal in Finder", false, move |s| s.reveal(&id2)).grow(1.))
        .child(
            button(
                if s.details { "Details ▴" } else { "Settings" },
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
                        .child(
                            label(
                                if let Some(m) = &j.mirror {
                                    format!("{} verified mirrors · SHA-256 required", m.urls.len())
                                } else {
                                    j.host()
                                },
                                14.,
                                550.,
                                MUTED,
                            )
                            .truncate(),
                        )
                        .child(
                            row()
                                .items_center()
                                .gap(8.)
                                .child(el().size(8., 8.).radius(4.).fill(c(state_color(j.status))))
                                .child(label(
                                    if j.status == Status::Downloading
                                        && j.total.is_some_and(|t| t > 0 && j.downloaded >= t)
                                    {
                                        "Finishing"
                                    } else {
                                        j.status.label()
                                    },
                                    15.,
                                    800.,
                                    state_color(j.status),
                                ))
                                .child(space())
                                .child(
                                    if !matches!(j.status, Status::Completed | Status::Cancelled) {
                                        setting_picker(
                                            format!("Priority: {}", priority_title(j.priority)),
                                            format!("quick-priority-{}", j.id),
                                            j.id.clone(),
                                            priority_menu,
                                            true,
                                        )
                                    } else {
                                        el()
                                    },
                                ),
                        ),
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
        .child(
            row()
                .items_center()
                .gap(8.)
                .child(label("Downloaded bytes", 15., 800., INK))
                .child(space())
                .child(
                    label(
                        if j.status == Status::Queued
                            && (s.hold_remaining() > 0 || !s.window_open())
                        {
                            "Waiting for scheduled start."
                        } else if j.status == Status::Paused && j.torrent.is_some() {
                            "Direct-peer torrent restarts on resume."
                        } else if j.status == Status::Paused && j.mirror.is_some() {
                            "Verified mirror set restarts on resume."
                        } else if j.status == Status::Paused
                            && url::Url::parse(&j.url)
                                .is_ok_and(|u| matches!(u.scheme(), "ftp" | "ftps"))
                        {
                            "FTP(S) restarts from the beginning on resume."
                        } else {
                            state_note(j.status)
                        },
                        11.,
                        550.,
                        MUTED,
                    )
                    .wrap(),
                ),
        )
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
    if j.status == Status::Completed {
        let ext = file_ext(j).to_ascii_lowercase();
        let mut tools = row().gap(8.).items_center();
        let mut any = false;
        if crate::workflows::can_preview(&j.destination) {
            let id = j.id.clone();
            tools = tools.child(button("Quick Look", false, move |s| s.preview_file(&id)));
            any = true;
        }
        if ext == "zip" {
            let id = j.id.clone();
            tools = tools.child(
                button("Inspect ZIP", false, move |s| s.file_workflow(&id, false))
                    .disabled(s.workflow_busy()),
            );
            any = true;
        }
        if crate::workflows::can_convert_audio(&j.destination) {
            let id = j.id.clone();
            tools = tools.child(
                button("Make M4A copy", false, move |s| s.file_workflow(&id, true))
                    .disabled(s.workflow_busy()),
            );
            any = true;
        }
        if crate::video_convert::can_convert_video(&j.destination) {
            let id = j.id.clone();
            tools = tools.child(
                button("Make 720p M4V", false, move |s| s.video_workflow(&id))
                    .disabled(s.workflow_busy()),
            );
            any = true;
        }
        if s.workflow_busy() {
            tools = tools.child(button("Cancel local task", false, State::cancel_workflow));
            any = true;
        }
        if any {
            out = out
                .child(rule())
                .child(label("Local file tools", 14., 800., INK))
                .child(tools);
        }
        if let Some((id, summary)) = &s.archive_summary {
            if id == &j.id {
                let mut content = col()
                    .gap(6.)
                    .padding(10.)
                    .border(1., c(BORDER))
                    .radius(6.)
                    .child(label(
                        format!("ZIP directory · {} entries", summary.count),
                        15.,
                        800.,
                        INK,
                    ))
                    .child(
                        label(
                            format!(
                                "{} compressed · {} expanded · {} encrypted · {} unsafe paths",
                                bytes(summary.compressed),
                                bytes(summary.uncompressed),
                                summary.encrypted_count,
                                summary.unsafe_count
                            ),
                            12.,
                            550.,
                            MUTED,
                        )
                        .wrap(),
                    )
                    .child(meta(
                        "Inspect directory metadata, then select a safe individual member.",
                    ));
                if let Some((selected, member)) = &s.extract_selection {
                    if selected == &j.id {
                        let id = j.id.clone();
                        content = content.child(
                            col()
                                .gap(7.)
                                .padding(10.)
                                .border(1., c(BORDER))
                                .radius(6.)
                                .child(label("Confirm extraction", 14., 800., INK))
                                .child(label(member.name.clone(), 12., 650., MUTED).wrap())
                                .child(
                                    label(
                                        format!(
                                            "New sibling file: {} · {}",
                                            member.filename,
                                            bytes(member.uncompressed)
                                        ),
                                        12.,
                                        600.,
                                        INK,
                                    )
                                    .wrap(),
                                )
                                .child(
                                    row()
                                        .items_center()
                                        .gap(8.)
                                        .child(button("Cancel", false, |s| {
                                            s.extract_selection = None
                                        }))
                                        .child(
                                            button("Extract this file", true, move |s| {
                                                s.extract_member(&id)
                                            })
                                            .disabled(s.workflow_busy()),
                                        ),
                                ),
                        );
                    }
                }
                for (index, entry) in summary.entries.iter().enumerate() {
                    let id = j.id.clone();
                    content = content.child(
                        row()
                            .items_center()
                            .gap(8.)
                            .child(
                                label(
                                    entry.name.clone(),
                                    12.,
                                    600.,
                                    if entry.unsafe_path { RED } else { INK },
                                )
                                .grow(1.)
                                .truncate(),
                            )
                            .child(meta(if entry.directory {
                                "Folder".into()
                            } else {
                                bytes(entry.uncompressed)
                            }))
                            .child(
                                button("Select", false, move |s| s.prepare_member(&id, index))
                                    .disabled(
                                        entry.directory
                                            || entry.encrypted
                                            || entry.unsafe_path
                                            || s.workflow_busy(),
                                    ),
                            ),
                    );
                }
                if summary.count > summary.entries.len() {
                    content = content.child(meta(format!(
                        "Showing first {} entries",
                        summary.entries.len()
                    )));
                }
                out = out.child(content);
            }
        }
    }
    if !j.error.is_empty() {
        out = out.child(label(&j.error, 12., 600., RED).wrap());
    }
    out
}
fn settings(s: &State) -> El {
    col()
        .grow(1.)
        .min_w(0.)
        .padding(18.)
        .gap(15.)
        .min_h(0.)
        .scroll(ScrollSpec { stick_bottom: false })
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
        .child(rule())
        .child(label("Bandwidth limit", 15., 800., INK))
        .child(
            row().gap(8.).items_center()
                .child(button("Unlimited", s.bandwidth == 0, |s| s.set_bandwidth(0)))
                .child(button("256 KB/s", s.bandwidth == 256*1024, |s| s.set_bandwidth(256*1024)))
                .child(button("1 MB/s", s.bandwidth == 1024*1024, |s| s.set_bandwidth(1024*1024)))
                .child(button("5 MB/s", s.bandwidth == 5*1024*1024, |s| s.set_bandwidth(5*1024*1024))),
        )
        .child(label("Shared across all transfers. Applies to payload, not network framing.", 12., 500., MUTED).wrap())
        .child(rule())
        .child(label("Scheduled starts", 15., 800., INK))
        .child(label(if s.hold_remaining() > 0 {
            format!("New transfers held until delay expires (about {} min).", s.hold_remaining().div_ceil(60))
        } else { "New transfers start when a slot is available.".into() }, 12., 550., MUTED).wrap())
        .child(row().gap(8.).items_center()
            .child(button("Start now", s.hold_remaining()==0, |s| s.hold_starts(0)))
            .child(button("In 15 min", false, |s| s.hold_starts(15)))
            .child(button("In 1 hour", false, |s| s.hold_starts(60)))
            .child(button("In 24 hours", false, |s| s.hold_starts(1440))))
        .child(label("Active transfers are unaffected. BAM must stay open; restart never starts transfers automatically.", 12., 500., MUTED).wrap())
        .child(rule())
        .child(label("Daily start window", 15., 800., INK))
        .child(label(if s.daily_window.is_some() {
            if s.window_open() {"Enabled · starts allowed now"} else {"Enabled · new starts held"}
        } else {"Disabled · no recurring restriction"},12.,650.,MUTED))
        .child(row().items_center().gap(8.)
            .child(meta("From"))
            .child(input(&s.window_start,"window-start","22:00",|s|&mut s.window_start).w(80.))
            .child(meta("To"))
            .child(input(&s.window_end,"window-end","06:00",|s|&mut s.window_end).w(80.))
            .child(button("Enable / update",s.daily_window.is_some(),|s|s.apply_daily_window(true)))
            .child(button("Disable",false,|s|s.apply_daily_window(false)).disabled(s.daily_window.is_none())))
        .child(label("Local time, including overnight windows. Starts only while BAM is open; active files continue.",12.,500.,MUTED).wrap())
        .child(rule())
        .child(label("Appearance",15.,800.,INK))
        .child(row().gap(8.).items_center()
            .child(button("Comic paper",!s.dark_theme,|s|s.set_theme(false)))
            .child(button("Midnight ink",s.dark_theme,|s|s.set_theme(true))))
        .child(rule())
        .child(label("After downloads finish",15.,800.,INK))
        .child(row().items_center().gap(8.)
            .child(label(if s.shutdown_armed||s.shutdown_ready {"Shutdown confirmation armed"} else {"No power action"},13.,650.,MUTED).grow(1.).wrap())
            .child(button(if s.shutdown_armed||s.shutdown_ready {"Cancel"} else {"Ask to shut down"},false,State::arm_shutdown)))
        .child(label("Session only. BAM still asks for confirmation after successful completion; no forced shutdown.",12.,500.,MUTED).wrap())
        .child(rule())
        .child(label("Local control", 15., 800., INK))
        .child(row().items_center().gap(10.)
            .child(label(if s.local_control_enabled() { "Enabled for this session" } else { "Off · same Mac account only" }, 13., 650., MUTED).grow(1.).wrap())
            .child(button(if s.local_control_enabled() { "Disable" } else { "Enable this session" }, false, State::toggle_local_control)))
        .child(label("No network listener. Same-account CLI can read totals, pause or resume.", 12., 500., MUTED).wrap())
        .child(button("Save", true, |s| {
            if s.save() {
                s.message = "Settings saved".into()
            }
        }))
}
fn halftone() -> El {
    let accent = c(YELLOW);
    let ink = Color::srgb(if palette_dark() { 0x171511 } else { INK });
    canvas_with(move |sz, _| {
        let w = sz[0];
        let h = sz[1];
        let mut shape = Shape::new().fill(
            vec![[w * 0.28, 0.], [w, 0.], [w - 14., h], [w * 0.14, h]],
            accent,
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
                    ink,
                );
            }
        }
        shape
    })
    .grow(1.)
    .h(20.)
}
pub fn view(s: &State, _: &mut Cx<State>) -> El {
    DARK.with(|v| v.set(s.dark_theme));
    let active = s
        .jobs
        .iter()
        .filter(|j| {
            matches!(
                j.status,
                Status::Downloading | Status::Pausing | Status::Cancelling
            )
        })
        .count();
    let waiting = s.jobs.iter().filter(|j| j.status == Status::Queued).count();
    let paused = s.jobs.iter().filter(|j| j.status == Status::Paused).count();
    let failed = s.jobs.iter().filter(|j| j.status == Status::Failed).count();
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
                s.remove_target = None;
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
                        .filter(|j| {
                            matches!(
                                j.status,
                                Status::Downloading | Status::Pausing | Status::Cancelling
                            )
                        })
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
                    "Paused",
                    jobs.iter()
                        .copied()
                        .filter(|j| j.status == Status::Paused)
                        .collect(),
                ),
                (
                    "Failed",
                    jobs.iter()
                        .copied()
                        .filter(|j| j.status == Status::Failed)
                        .collect(),
                ),
                (
                    "Completed",
                    jobs.iter()
                        .copied()
                        .filter(|j| j.status == Status::Completed)
                        .collect(),
                ),
                (
                    "Cancelled",
                    jobs.iter()
                        .copied()
                        .filter(|j| j.status == Status::Cancelled)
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
    let removal = s
        .remove_target
        .as_ref()
        .and_then(|id| s.jobs.iter().find(|j| &j.id == id));
    let right = if let Some(j) = removal {
        removal_confirmation(s, j)
    } else if s.show_add {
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
    if s.shutdown_ready {
        root = root.child(
            row()
                .items_center()
                .gap(8.)
                .padding(9.)
                .border(1., c(AMBER))
                .child(
                    label(
                        "Watched downloads finished. Request macOS shutdown?",
                        13.,
                        750.,
                        INK,
                    )
                    .grow(1.)
                    .wrap(),
                )
                .child(button("Cancel", false, State::cancel_shutdown))
                .child(button("Shut down…", true, State::request_shutdown)),
        );
    }
    // Native menu action reports progress inside the same app without blocking
    // the transfer UI. Opening the verified DMG requires another explicit click.
    use crate::update::View as Update;
    if !matches!(s.updater.view, Update::Idle) {
        let (message, action) = match &s.updater.view {
            Update::Idle => unreachable!(),
            Update::Checking => ("Checking for updates…".to_owned(), None),
            Update::Current => (
                format!("BAM {} is up to date.", env!("CARGO_PKG_VERSION")),
                None,
            ),
            Update::Available(r) => (
                format!("BAM {} is available.", r.version),
                Some(button("Download update", true, |s| s.updater.download())),
            ),
            Update::Downloading => ("Downloading and verifying the update…".to_owned(), None),
            Update::Ready(r, _) => (
                format!("BAM {} installer verified.", r.version),
                Some(button("Open installer…", true, |s| s.updater.open())),
            ),
            Update::Opening => ("Verifying and opening installer…".to_owned(), None),
            Update::Opened => (
                "Installer opened. Quit BAM and drag the new app to Applications to update."
                    .to_owned(),
                None,
            ),
            Update::Error(e) => (
                e.to_string(),
                Some(button("Try again", false, |s| s.updater.check())),
            ),
        };
        let mut banner = row()
            .items_center()
            .gap(8.)
            .padding(9.)
            .border(1., c(INK))
            .child(label(&message, 13., 650., INK).grow(1.).wrap());
        if let Some(action) = action {
            banner = banner.child(action);
        }
        if !matches!(
            s.updater.view,
            Update::Checking | Update::Downloading | Update::Opening
        ) {
            banner = banner.child(button("Dismiss", false, |s| s.updater.dismiss()));
        }
        root = root.child(banner);
    }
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
                if failed > 0 {
                    format!(
                        "{active} active · {waiting} waiting · {paused} paused · {failed} failed"
                    )
                } else {
                    format!("{active} active · {waiting} waiting · {paused} paused")
                },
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
