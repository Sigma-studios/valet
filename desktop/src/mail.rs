//! New mail, told. The window can't receive Web Push as a browser does, so
//! while valet runs (its window open or not) it asks valet every minute what
//! came into the inboxes since it last looked, as the Android app does
//! (/mail/new.json), and shows it as valet words it.

use notify_rust::Hint;
use notify_rust::Notification;
use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;

/// How often it looks.
pub const EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// What /mail/new.json answers.
#[derive(Deserialize, Debug)]
pub struct NewMail {
    pub last: i64,
    #[serde(default)]
    pub notes: Vec<Note>,
}

/// One notification, as valet words it (valet's `notify::Note`).
#[derive(Deserialize, Debug, Clone)]
pub struct Note {
    /// `mail-<id>`, or `mail` for several: a later one of the same tag replaces it.
    pub tag: String,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub account: String,
    /// The page that shows it.
    pub url: String,
    /// The message, to mark read; none for several.
    pub message: Option<i64>,
}

/// What was clicked on a notification.
#[derive(Debug)]
pub enum Clicked {
    Open(String),
    MarkRead { message: i64 },
}

/// The script that asks valet, from the page so that its login goes along.
/// It answers through the IPC channel, as `{"mail": …}`.
pub fn look_script(after: Option<i64>) -> String {
    let query = after.map(|a| format!("?after={a}")).unwrap_or_default();
    format!(
        "fetch('/mail/new.json{query}', {{ credentials: 'same-origin', cache: 'no-store' }})\
         .then((r) => r.ok ? r.json() : null)\
         .then((mail) => {{ if (mail) window.ipc.postMessage(JSON.stringify({{ mail }})); }})\
         .catch(() => {{}});"
    )
}

/// The script that marks a message read, from the page for its login.
pub fn mark_read_script(message: i64) -> String {
    format!("fetch('/msg/{message}/seen', {{ method: 'POST', credentials: 'same-origin' }}).catch(() => {{}});")
}

pub struct Mail {
    file: PathBuf,
    /// The last arrival seen; none until valet told it, the first time.
    pub after: Option<i64>,
    /// The notification shown for each tag, to replace it.
    shown: HashMap<String, u32>,
}

impl Mail {
    pub fn new(data: &std::path::Path) -> Self {
        let file = data.join("mail-after");
        let after = std::fs::read_to_string(&file).ok().and_then(|s| s.trim().parse().ok());
        Self { file, after, shown: HashMap::new() }
    }

    /// What valet answered. The notes are shown unless `quiet` (the window
    /// is in front, where the new mail shows itself).
    pub fn answered(&mut self, mail: NewMail, quiet: bool, clicked: impl Fn(Clicked) + Clone + Send + 'static) {
        // The first look only learns where valet's list is.
        if self.after.is_some() && !quiet {
            for note in mail.notes {
                self.show(note, clicked.clone());
            }
        }
        if self.after != Some(mail.last) {
            self.after = Some(mail.last);
            let _ = std::fs::write(&self.file, mail.last.to_string());
        }
    }

    fn show(&mut self, note: Note, clicked: impl Fn(Clicked) + Send + 'static) {
        let body = if note.account.is_empty() { note.body.clone() } else { format!("{}\n{}", note.body, note.account) };
        let mut n = Notification::new();
        n.appname("valet")
            .summary(&note.title)
            .body(&body)
            .icon("valet")
            .hint(Hint::DesktopEntry("valet".into()))
            .hint(Hint::Category("email.arrived".into()))
            .action("default", "Open");
        if note.message.is_some() {
            n.action("read", "Mark as read");
        }
        if let Some(id) = self.shown.get(&note.tag) {
            n.id(*id);
        }
        match n.show() {
            Ok(handle) => {
                self.shown.insert(note.tag.clone(), handle.id());
                std::thread::spawn(move || {
                    handle.wait_for_action(|action| match action {
                        "default" => clicked(Clicked::Open(note.url.clone())),
                        "read" => {
                            if let Some(message) = note.message {
                                clicked(Clicked::MarkRead { message });
                            }
                        }
                        _ => {}
                    });
                });
            }
            Err(e) => eprintln!("valet: new mail not shown: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_valet_answers() {
        let json = r#"{"last": 42, "notes": [
            {"tag": "mail-7", "title": "Ann", "body": "Hi\nthere", "account": "", "url": "/inbox?open=7", "message": 7},
            {"tag": "mail", "title": "3 new messages", "body": "…", "account": "Work", "url": "/inbox", "message": null}
        ]}"#;
        let mail: NewMail = serde_json::from_str(json).unwrap();
        assert_eq!(mail.last, 42);
        assert_eq!(mail.notes[0].message, Some(7));
        assert_eq!(mail.notes[1].message, None);
        assert_eq!(mail.notes[1].account, "Work");
    }

    #[test]
    fn the_first_look_asks_without_after() {
        assert!(look_script(None).contains("'/mail/new.json'"));
        assert!(look_script(Some(5)).contains("'/mail/new.json?after=5'"));
    }

    #[test]
    fn the_first_look_shows_nothing_and_remembers() {
        let dir = std::env::temp_dir().join(format!("valet-desktop-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut mail = Mail::new(&dir);
        assert_eq!(mail.after, None);
        mail.answered(NewMail { last: 9, notes: Vec::new() }, false, |_| {});
        assert_eq!(Mail::new(&dir).after, Some(9));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
