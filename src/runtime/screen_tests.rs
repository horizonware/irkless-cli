use std::sync::Mutex;
use std::time::{Duration, Instant};

use ratatui::{TerminalOptions, Viewport};

use super::*;
use crate::models::{Attachment, Task};

const JPEG: &[u8] = include_bytes!("../../tests/fixtures/preview/progressive.jpg");
const SIZE: Rect = Rect::new(0, 0, 150, 50);

/// What the terminal was sent.
#[derive(Clone, Default)]
struct Sent(Arc<Mutex<Vec<u8>>>);

impl Write for Sent {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Sent {
    /// The text sent since the last call.
    fn take(&self) -> String {
        String::from_utf8(std::mem::take(&mut *self.0.lock().unwrap())).unwrap()
    }
}

fn terminal(sent: &Sent) -> Terminal<CrosstermBackend<Sent>> {
    let options = TerminalOptions {
        viewport: Viewport::Fixed(SIZE),
    };
    Terminal::with_options(CrosstermBackend::new(sent.clone()), options).unwrap()
}

fn app(protocol: Protocol) -> App {
    let attachment: Attachment = serde_json::from_str(r#"{"id":"a1","filename":"a.jpg"}"#).unwrap();
    let task = Task {
        id: "t1".to_string(),
        title: "Task".to_string(),
        is_in_inbox: true,
        attachments: vec![attachment],
        ..Default::default()
    };
    let mut app = App::new(vec![], vec![], vec![task], vec![], None);
    app.image_preview.protocol = Some(protocol);
    app.task_list.state.select(Some(0));
    app.selected_column = 2;
    app.update_info_items();
    let key = crate::app::attachments::preview_cache_key("a1");
    app.image_preview.cache.insert(key, JPEG.to_vec());
    app
}

/// Draw and poll until the image is on screen.
fn show_image(screen: &mut Screen<'_, Sent>, app: &mut App) {
    for _ in 0..2_000 {
        screen.draw(app).unwrap();
        if screen.placed.is_some() {
            return;
        }
        app.poll_image_preview(Instant::now(), None, || (10, 20));
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("no image");
}

const SHOW: &str = "\x1b_Ga=T,";
const REMOVE: &str = "\x1b_Ga=d,d=I,";

#[test]
fn an_image_is_sent_once_and_ordinary_redraws_leave_it_alone() {
    let (sent, mut app) = (Sent::default(), app(Protocol::Kitty));
    let mut terminal = terminal(&sent);
    let mut screen = Screen::new(&mut terminal, false);
    show_image(&mut screen, &mut app);
    let text = sent.take();
    assert_eq!(text.matches(SHOW).count(), 1);
    assert!(!text.contains(REMOVE));

    app.undo.feedback = Some("something else changed".to_string());
    screen.draw(&mut app).unwrap();
    screen.draw(&mut app).unwrap();
    let text = sent.take();
    assert!(!text.contains("\x1b_G"), "{text:?}");
}

#[test]
fn an_image_goes_when_the_cursor_moves_or_something_covers_it() {
    let (sent, mut app) = (Sent::default(), app(Protocol::Kitty));
    let mut terminal = terminal(&sent);
    let mut screen = Screen::new(&mut terminal, false);
    show_image(&mut screen, &mut app);
    sent.take();

    app.show_help = true;
    screen.draw(&mut app).unwrap();
    let text = sent.take();
    assert!(text.contains(REMOVE) && !text.contains(SHOW));
    app.show_help = false;
    screen.draw(&mut app).unwrap();
    assert!(sent.take().contains(SHOW), "back when the overlay closes");

    app.move_info_selection(1);
    app.poll_image_preview(Instant::now(), None, || (10, 20));
    screen.draw(&mut app).unwrap();
    let text = sent.take();
    assert!(text.contains(REMOVE) && !text.contains(SHOW));
    screen.draw(&mut app).unwrap();
    assert!(!sent.take().contains("\x1b_G"), "removed once");
}

#[test]
fn an_image_is_sent_again_after_a_clear_a_resize_or_a_new_theme() {
    let (sent, mut app) = (Sent::default(), app(Protocol::Kitty));
    let mut terminal = terminal(&sent);
    let mut screen = Screen::new(&mut terminal, false);
    show_image(&mut screen, &mut app);
    sent.take();

    // As `clear` does; the rest of it needs a real terminal.
    screen.remove_image(Some(Protocol::Kitty)).unwrap();
    assert!(sent.take().contains(REMOVE));
    screen.draw(&mut app).unwrap();
    assert!(sent.take().contains(SHOW));

    // The terminal clears itself when its size changes.
    screen.area = Rect::new(0, 0, 90, 40);
    screen.draw(&mut app).unwrap();
    let text = sent.take();
    assert!(text.contains(REMOVE) && text.contains(SHOW));

    let old = app.current_theme.bg_app;
    let other = crate::theme::ALL_THEMES.iter().find(|t| t.bg_app != old);
    app.current_theme = other.unwrap();
    screen.draw(&mut app).unwrap();
    let text = sent.take();
    assert!(text.contains(REMOVE) && text.contains(SHOW));
}

#[test]
fn an_iterm2_image_goes_with_a_full_redraw() {
    let (sent, mut app) = (Sent::default(), app(Protocol::Iterm2));
    let mut terminal = terminal(&sent);
    let mut screen = Screen::new(&mut terminal, false);
    show_image(&mut screen, &mut app);
    assert_eq!(sent.take().matches("\x1b]1337;File=").count(), 1);

    app.loop_flags.needs_clear = false;
    app.show_help = true;
    screen.draw(&mut app).unwrap();
    assert!(app.loop_flags.needs_clear);
    assert!(!sent.take().contains("\x1b]1337"));
}

#[test]
fn a_terminal_without_images_is_sent_none() {
    let (sent, mut app) = (Sent::default(), app(Protocol::Kitty));
    app.image_preview.protocol = None;
    let mut terminal = terminal(&sent);
    let mut screen = Screen::new(&mut terminal, false);
    let later = Instant::now() + Duration::from_secs(60);
    for _ in 0..3 {
        screen.draw(&mut app).unwrap();
        app.poll_image_preview(later, None, || (10, 20));
    }
    let text = sent.take();
    assert!(!text.contains("\x1b_G") && !text.contains("\x1b]1337"));
}
