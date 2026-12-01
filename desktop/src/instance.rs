//! One valet at a time: a second launch hands its page to the first, which
//! opens it and comes forward, then quits. So the launcher's Mail, Calendar
//! and Write switch the open window rather than opening another.

use std::io::BufRead;
use std::io::BufReader;
use std::io::Write;
use std::os::unix::net::UnixListener;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

/// What a launch asks of the running valet.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub struct Launch {
    /// The page to open, as given on the command line; none for the window as it is.
    pub page: Option<String>,
    /// Started with the session: stay hidden.
    pub background: bool,
}

fn socket() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    dir.join("valet-desktop.sock")
}

/// Hands the launch to a valet already running. `true` if one took it.
pub fn hand_over(launch: &Launch) -> bool {
    let Ok(mut stream) = UnixStream::connect(socket()) else { return false };
    let line = serde_json::to_string(launch).unwrap_or_default();
    stream.write_all(format!("{line}\n").as_bytes()).is_ok()
}

/// Listens for later launches, handing each to `on_launch` (from another thread).
pub fn listen(on_launch: impl Fn(Launch) + Send + 'static) {
    let path = socket();
    // None answered, so what's there is left from a valet that crashed.
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("valet: later launches will open their own window: {e}");
            return;
        }
    };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut line = String::new();
            if BufReader::new(stream).read_line(&mut line).is_ok()
                && let Ok(launch) = serde_json::from_str(&line)
            {
                on_launch(launch);
            }
        }
    });
}
