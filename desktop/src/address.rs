//! Where valet is, and which addresses are its own.

use std::path::PathBuf;

/// The file that keeps valet's address, once given.
pub fn saved_file() -> PathBuf {
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("valet").join("desktop-server")
}

/// `https://mail.example.com`, from what was typed: the scheme added if
/// missing, the trailing slashes and any path dropped.
pub fn server(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let with_scheme = if typed.contains("://") { typed.to_string() } else { format!("https://{typed}") };
    let (scheme, rest) = with_scheme.split_once("://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    if host.is_empty() || !matches!(scheme, "http" | "https") {
        return None;
    }
    Some(format!("{scheme}://{host}"))
}

/// The address of valet, from `--server`, `VALET_URL`, or the file it was saved in.
pub fn configured(arg: Option<&str>) -> Option<String> {
    arg.map(String::from)
        .or_else(|| std::env::var("VALET_URL").ok())
        .or_else(|| std::fs::read_to_string(saved_file()).ok())
        .and_then(|s| server(&s))
}

pub fn save(server: &str) -> std::io::Result<()> {
    let file = saved_file();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(file, format!("{server}\n"))
}

/// Whether the address is one of valet's pages.
pub fn ours(server: &str, url: &str) -> bool {
    url.strip_prefix(server).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
}

/// The address of a page given on the command line: `calendar`, `/calendar`,
/// or one of valet's addresses. Anything else opens the mail.
pub fn page(server: &str, page: &str) -> String {
    if ours(server, page) {
        page.to_string()
    } else if page.contains("://") {
        format!("{server}/inbox")
    } else {
        format!("{server}/{}", page.trim_start_matches('/'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_is_scheme_and_host() {
        assert_eq!(server("mail.example.com").as_deref(), Some("https://mail.example.com"));
        assert_eq!(server(" https://mail.example.com/inbox/ \n").as_deref(), Some("https://mail.example.com"));
        assert_eq!(server("http://localhost:8080").as_deref(), Some("http://localhost:8080"));
        assert_eq!(server("ftp://x"), None);
        assert_eq!(server(""), None);
    }

    #[test]
    fn ours_is_the_same_host_only() {
        let s = "https://mail.example.com";
        assert!(ours(s, "https://mail.example.com"));
        assert!(ours(s, "https://mail.example.com/inbox?x=1"));
        assert!(!ours(s, "https://mail.example.com.evil.org/"));
        assert!(!ours(s, "https://example.com/"));
    }

    #[test]
    fn pages_from_the_command_line() {
        let s = "https://mail.example.com";
        assert_eq!(page(s, "calendar"), "https://mail.example.com/calendar");
        assert_eq!(page(s, "/compose"), "https://mail.example.com/compose");
        assert_eq!(page(s, "https://mail.example.com/msg/3"), "https://mail.example.com/msg/3");
        assert_eq!(page(s, "https://elsewhere.org/"), "https://mail.example.com/inbox");
    }
}
