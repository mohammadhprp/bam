mod engine;
mod queue;
mod segment;
mod ui;
use queue::State;
use rune::{App, AppSpec, Key, KeyEvent, Tx};
fn key(s: &mut State, e: &KeyEvent, tx: &mut Tx) -> bool {
    match e.key {
        Key::Command('n') => {
            s.tab = 0;
            s.show_add = true;
            tx.focus("url", false);
            true
        }
        Key::Command('q') => {
            s.stop();
            tx.quit();
            true
        }
        Key::Enter if s.show_add && !s.url.text.trim().is_empty() => {
            s.add();
            true
        }
        _ => false,
    }
}
fn main() {
    let app = App::new(AppSpec {
        on_key: Some(key),
        min_size: Some((840., 620.)),
        ..AppSpec::new("BAM", (1080., 720.), State::new, ui::view)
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
