//! `g x`: open the first web or mail link in the focused task's notes with the
//! system handler (`core::links`). The terminal shows notes as plain text, so
//! this is the CLI's way to follow a link in them.

use super::App;
use crate::core::links::{first_link, opener_command};

impl App {
    /// The link `g x` should open for the focused task, with the feedback line
    /// set either way. `None` when there is no task or no link.
    pub(crate) fn notes_link_to_open(&mut self) -> Option<String> {
        // The sidebar's cursor isn't on a task, whatever the task list holds.
        let id = if self.selected_column == 0 {
            None
        } else {
            self.focused_task_id()
        };
        let Some(id) = id else {
            self.undo.feedback = Some("No task selected".to_string());
            return None;
        };
        let link = self
            .data
            .tasks
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.notes.as_deref())
            .and_then(first_link)
            .map(str::to_string);
        self.undo.feedback = Some(link.as_ref().map_or_else(
            || "No link in this task's notes".to_string(),
            |url| format!("Opening {url}"),
        ));
        link
    }

    /// Open the focused task's first notes link (`g x`).
    pub(crate) fn open_notes_link(&mut self) {
        let Some(url) = self.notes_link_to_open() else {
            return;
        };
        let (program, args) = opener_command(&url);
        match std::process::Command::new(program)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            // Reap the opener in the background so it never lingers as a zombie.
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            }
            Err(e) => {
                log::warn!("open notes link with {program}: {e}");
                self.undo.feedback = Some(format!("Couldn't open the link: {program} failed"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use crate::models::Task;

    fn app_with_notes(notes: Option<&str>) -> App {
        let mut app = App::new(
            vec![],
            vec![],
            vec![Task {
                id: "t1".to_string(),
                title: "task".to_string(),
                is_in_inbox: true,
                notes: notes.map(str::to_string),
                ..Task::default()
            }],
            vec![],
            None,
        );
        app.task_list.state.select(Some(0));
        app.selected_column = 1;
        app
    }

    #[test]
    fn picks_the_first_link_in_the_focused_tasks_notes() {
        let mut app = app_with_notes(Some("ref [doc](https://example.com/doc) and http://b.io"));
        assert_eq!(
            app.notes_link_to_open().as_deref(),
            Some("https://example.com/doc")
        );
        assert_eq!(
            app.undo.feedback.as_deref(),
            Some("Opening https://example.com/doc")
        );
    }

    #[test]
    fn says_so_when_the_notes_have_no_link() {
        let mut app = app_with_notes(Some("plain text"));
        assert_eq!(app.notes_link_to_open(), None);
        assert_eq!(
            app.undo.feedback.as_deref(),
            Some("No link in this task's notes")
        );
        let mut app = app_with_notes(None);
        assert_eq!(app.notes_link_to_open(), None);
    }
}
