mod batch_suggestion;
mod engine;
mod filename;
mod files;
mod ftp;
mod integration;
mod local_output;
mod mirrors;
mod queue;
#[cfg(any(test, feature = "blood-kernel"))]
mod ranking;
mod removal;
mod schedule;
mod segment;
mod torrent;
mod traffic;
mod ui;
mod update;
mod video_convert;
mod workflows;
mod zip_extract;
use queue::State;
use rune::{App, AppSpec, Key, KeyEvent, Tx};
fn key(s: &mut State, e: &KeyEvent, tx: &mut Tx) -> bool {
    match e.key {
        Key::Command('n') => {
            s.open_add();
            tx.focus("url", false);
            true
        }
        Key::Command('q') => {
            if s.trashing {
                s.message = "Wait for file removal to finish before quitting.".into();
                return true;
            }
            s.stop();
            tx.quit();
            true
        }
        Key::Escape if s.show_add => {
            s.show_add = false;
            true
        }
        _ => false,
    }
}
fn main() {
    if let Some(code) = integration::dispatch_cli() {
        std::process::exit(code);
    }
    let app = App::new(AppSpec {
        on_key: Some(key),
        min_size: Some((860., 580.)),
        ..AppSpec::new("BAM", (960., 620.), State::new, ui::view)
    })
    .menu_item(
        rune::MenuItem::new("Check for Updates…", |s: &mut State, _| s.updater.check())
            .id("bam-check-updates"),
    )
    .on_close_request(|s, _| {
        if s.trashing {
            s.message = "Wait for file removal to finish before closing.".into();
            rune::CloseResponse::Defer
        } else {
            rune::CloseResponse::Close
        }
    })
    .on_quit_request(|s, _| {
        if s.trashing {
            s.message = "Wait for file removal to finish before quitting.".into();
            rune::QuitResponse::Defer
        } else {
            rune::QuitResponse::Quit
        }
    })
    .on_close(|s, _| s.stop())
    .on_quit(|s, _| s.stop());
    let ticker = app.handle();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(250));
            ticker.update_if(|s, _| s.tick());
        }
    });
    app.run();
}
