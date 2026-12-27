mod batch_suggestion;
mod engine;
mod files;
mod queue;
mod segment;
mod traffic;
mod ui;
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
