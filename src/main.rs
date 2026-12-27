mod batch_suggestion;
mod engine;
mod files;
mod ftp;
mod integration;
mod mirrors;
mod queue;
#[cfg(any(test, feature = "blood-kernel"))]
mod ranking;
mod segment;
mod traffic;
mod ui;
mod workflows;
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
    .on_close(|s, _| s.stop());
    let ticker = app.handle();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(250));
            ticker.update_if(|s, _| s.tick());
        }
    });
    app.run();
}
