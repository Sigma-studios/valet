//! The link that joins an event's online meeting (Google Meet, Teams, Zoom…),
//! for a "Join" button: from the properties calendars put it in, else the
//! first link to a known meeting service in its place, its notes, or its
//! notes' HTML.

use percent_encoding::percent_decode_str;

/// Properties that hold the meeting itself: any web link in them is it.
const CONFERENCE: &[&str] = &["X-GOOGLE-CONFERENCE", "CONFERENCE", "X-MICROSOFT-SKYPETEAMSMEETINGURL", "X-MICROSOFT-ONLINEMEETINGEXTERNALLINK"];

/// Properties searched for a known service's link, in this order.
const TEXT: &[&str] = &["URL", "LOCATION", "DESCRIPTION", "X-ALT-DESC"];

/// The event's meeting link. `values(name)` gives every value of that
/// property (unescaped), the occurrence's own before its series'.
pub fn link(values: impl Fn(&str) -> Vec<String>) -> Option<String> {
    let first = |names: &[&str], keep: fn(String) -> Option<String>| {
        names.iter().flat_map(|n| values(n)).find_map(|v| urls(&v).find_map(keep))
    };
    first(CONFERENCE, |u| Some(unwrapped(u)).filter(|u| meeting(u) || web(u))).or_else(|| first(TEXT, |u| Some(unwrapped(u)).filter(|u| meeting(u))))
}

/// The web links in a text, as typed: up to a space, a quote or a bracket,
/// without the punctuation that ends a sentence; `&amp;` read as `&` (HTML).
fn urls(text: &str) -> impl Iterator<Item = String> + '_ {
    let lower = text.to_ascii_lowercase();
    let starts: Vec<usize> = lower.match_indices("http").map(|(i, _)| i).filter(|&i| lower[i..].starts_with("https://") || lower[i..].starts_with("http://")).collect();
    starts.into_iter().map(move |i| {
        let rest = &text[i..];
        let end = rest.find(|c: char| c.is_whitespace() || "<>\"'()[]{}|\\^`".contains(c)).unwrap_or(rest.len());
        rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']).replace("&amp;", "&")
    })
}

fn web(u: &str) -> bool {
    parts(u).is_some_and(|(host, _)| !host.is_empty())
}

/// Host (lower-cased, no port nor login) and path (with the query), of an
/// http(s) link.
fn parts(u: &str) -> Option<(String, &str)> {
    let rest = u.split_once("://").filter(|(s, _)| s.eq_ignore_ascii_case("https") || s.eq_ignore_ascii_case("http"))?.1;
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = rest[..cut].rsplit('@').next().unwrap_or("");
    let host = host.split(':').next().unwrap_or("").to_ascii_lowercase();
    Some((host, &rest[cut..]))
}

/// The link a redirect stands for (Outlook's Safe Links, Google's
/// `/url?q=`), else the link itself.
fn unwrapped(u: String) -> String {
    let Some((host, path)) = parts(&u) else { return u };
    let key = if host.ends_with(".safelinks.protection.outlook.com") {
        "url"
    } else if (host == "www.google.com" || host == "google.com") && path.starts_with("/url?") {
        "q"
    } else {
        return u;
    };
    let query = path.split_once('?').map_or("", |(_, q)| q);
    query
        .split('&')
        .find_map(|kv| kv.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v))
        .map(|v| percent_decode_str(&v.replace('+', " ")).decode_utf8_lossy().into_owned())
        .filter(|v| web(v))
        .unwrap_or(u)
}

/// Whether a link joins a meeting of a service known for them: the
/// meeting's own address, not the service's help or settings pages.
fn meeting(u: &str) -> bool {
    let Some((host, path)) = parts(u) else { return false };
    let h = host.as_str();
    let p = path.to_ascii_lowercase();
    let under = |domain: &str| h == domain || h.ends_with(&format!(".{domain}"));
    let any = |prefixes: &[&str]| prefixes.iter().any(|x| p.starts_with(x));
    let named = p.len() > 1 && !p.starts_with("/?") && !p.starts_with("/#");
    match h {
        "meet.google.com" => named && !any(&["/_meet", "/landing", "/new"]),
        "teams.microsoft.com" | "teams.live.com" | "gov.teams.microsoft.us" | "dod.teams.microsoft.us" | "teams.microsoft.us" => any(&["/l/meetup-join/", "/meet/", "/l/meet/"]),
        "meet.jit.si" | "8x8.vc" | "whereby.com" | "chime.aws" | "join.skype.com" | "meet.goto.com" | "visio.numerique.gouv.fr" | "app.livestorm.co" => named,
        "global.gotomeeting.com" | "app.gotomeeting.com" => p.starts_with("/join/"),
        "facetime.apple.com" => p.starts_with("/join"),
        "app.slack.com" => p.starts_with("/huddle/"),
        _ if under("zoom.us") || under("zoomgov.com") => any(&["/j/", "/my/", "/w/", "/s/", "/wc/"]),
        _ if under("webex.com") => ["/meet/", "/join/", "j.php", "/wbxmjs/", "/webappng/"].iter().any(|x| p.contains(x)),
        _ if under("bluejeans.com") => p.len() > 1 && p[1..].starts_with(|c: char| c.is_ascii_digit()),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(props: &[(&str, &str)]) -> Option<String> {
        link(|name| props.iter().filter(|(n, _)| *n == name).map(|(_, v)| v.to_string()).collect())
    }

    #[test]
    fn google_meet_from_its_property_or_the_notes() {
        assert_eq!(of(&[("X-GOOGLE-CONFERENCE", "https://meet.google.com/abc-defg-hij")]).as_deref(), Some("https://meet.google.com/abc-defg-hij"));
        let notes = "Join with Google Meet: https://meet.google.com/abc-defg-hij\nJoin by phone: https://tel.meet/abc-defg-hij?pin=123\n\nLearn more about Meet at: https://support.google.com/a/users/answer/9282720";
        assert_eq!(of(&[("DESCRIPTION", notes)]).as_deref(), Some("https://meet.google.com/abc-defg-hij"));
    }

    #[test]
    fn teams_skips_the_help_and_options_links() {
        let notes = "Microsoft Teams Need help?<https://aka.ms/JoinTeamsMeeting?omkt=fr-FR>\nJoin the meeting now<https://teams.microsoft.com/l/meetup-join/19%3ameeting_X%40thread.v2/0?context=%7b%22Tid%22%3a%22a%22%7d>\nMeeting ID: 123\nMeeting options<https://teams.microsoft.com/meetingOptions/?organizerId=1>";
        assert_eq!(of(&[("DESCRIPTION", notes)]).as_deref(), Some("https://teams.microsoft.com/l/meetup-join/19%3ameeting_X%40thread.v2/0?context=%7b%22Tid%22%3a%22a%22%7d"));
        assert_eq!(of(&[("LOCATION", "Microsoft Teams Meeting"), ("DESCRIPTION", "https://teams.microsoft.com/meet/3141592?p=abc.")]).as_deref(), Some("https://teams.microsoft.com/meet/3141592?p=abc"));
    }

    #[test]
    fn zoom_and_others_in_the_place() {
        assert_eq!(of(&[("LOCATION", "https://us02web.zoom.us/j/8123456789?pwd=xyz")]).as_deref(), Some("https://us02web.zoom.us/j/8123456789?pwd=xyz"));
        assert_eq!(of(&[("LOCATION", "Salle B, or meet.jit.si: https://meet.jit.si/TeamSync,")]).as_deref(), Some("https://meet.jit.si/TeamSync"));
        assert_eq!(of(&[("DESCRIPTION", "Find your local number: https://zoom.us/u/abc")]), None);
        assert_eq!(of(&[("DESCRIPTION", "https://acme.webex.com/acme/j.php?MTID=m123")]).as_deref(), Some("https://acme.webex.com/acme/j.php?MTID=m123"));
    }

    #[test]
    fn redirects_and_html_are_read_through() {
        let safe = "https://eur01.safelinks.protection.outlook.com/?url=https%3A%2F%2Fteams.microsoft.com%2Fl%2Fmeetup-join%2F19%253ameeting%2F0&data=05";
        assert_eq!(of(&[("DESCRIPTION", safe)]).as_deref(), Some("https://teams.microsoft.com/l/meetup-join/19%3ameeting/0"));
        let html = r#"<a href="https://www.google.com/url?q=https://meet.google.com/abc-defg-hij&amp;sa=D">Join</a>"#;
        assert_eq!(of(&[("X-ALT-DESC", html)]).as_deref(), Some("https://meet.google.com/abc-defg-hij"));
    }

    #[test]
    fn a_conference_property_counts_whatever_the_service() {
        assert_eq!(of(&[("CONFERENCE", "tel:+33123456789"), ("CONFERENCE", "https://video.example.org/room/42")]).as_deref(), Some("https://video.example.org/room/42"));
    }

    #[test]
    fn plain_links_are_no_meeting() {
        assert_eq!(of(&[("LOCATION", "12 rue de Rivoli, Paris"), ("DESCRIPTION", "Agenda: https://docs.google.com/document/d/1 and https://meet.google.com/")]), None);
    }
}
