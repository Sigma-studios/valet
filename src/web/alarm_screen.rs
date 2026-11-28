//! The alarm screen of valet's Android app: one look for every alarm. A
//! background (a picture, a GIF or a video), framed by dragging it on a
//! preview the phone's shape, always filling the screen; the buttons'
//! colours; and how long Snooze waits unless another length is picked from
//! its list. The app gets the look with its alarms (alarms.json) and keeps
//! a copy of the background, so alarms show it offline.

use axum::body::Body;
use axum::extract::{Multipart, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use maud::{PreEscaped, html};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Msg, St, assets, authed, back, flash, page};
use crate::App;

/// What Snooze's list offers, in minutes.
pub const SNOOZES: [u32; 9] = [1, 2, 3, 5, 10, 20, 30, 45, 60];
/// Bigger than this, a background is refused (the upload limit is 64 MB).
const MAX_BYTES: usize = 60 * 1024 * 1024;
const SETTING: &str = "alarm_screen";
const FILE: &str = "alarm_background";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Look {
    /// The Stop button's colour, `#rrggbb`.
    pub stop: String,
    /// Snooze's, `#rrggbb`; see-through (a fifth of it) when `glass`.
    pub snooze: String,
    pub glass: bool,
    /// How much the background is darkened, so the text reads: 0 to 80 (%).
    pub dim: u8,
    /// What Snooze itself waits, one of `SNOOZES`.
    pub snooze_minutes: u32,
    pub media: Option<Media>,
}

/// The background: its type, its version (when it was sent, in ms), and
/// how it's framed. It always covers the screen, `zoom` times more than
/// just enough; `x`, `y` (0 to 1) are the point of it at the screen's
/// middle, or as near as the screen being covered allows.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Media {
    #[serde(rename = "type")]
    pub ctype: String,
    pub v: i64,
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

impl Default for Look {
    fn default() -> Look {
        Look { stop: "#2563eb".into(), snooze: "#ffffff".into(), glass: true, dim: 30, snooze_minutes: 10, media: None }
    }
}

pub fn look(app: &App) -> Look {
    app.store.setting(SETTING).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// For the app (in alarms.json): the look, and where its background is.
pub fn for_app(app: &App) -> serde_json::Value {
    let l = look(app);
    let mut v = serde_json::to_value(&l).unwrap_or_default();
    if let Some(m) = &l.media {
        v["media"]["url"] = json!(background_url(m));
    }
    v
}

fn background_url(m: &Media) -> String {
    format!("/alarm-screen/background?v={}", m.v)
}

/// `#rrggbb`, lowercased, or `None`.
fn hex_color(s: &str) -> Option<String> {
    let s = s.trim();
    (s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())).then(|| s.to_ascii_lowercase())
}

/// What a file is, by its first bytes, if it is a picture or a video the
/// phone shows; else the type the browser said, if it says one.
fn media_type(data: &[u8], said: Option<&str>) -> Option<String> {
    let t = if data.starts_with(b"GIF8") {
        "image/gif"
    } else if data.starts_with(b"\x89PNG") {
        "image/png"
    } else if data.starts_with(b"\xFF\xD8\xFF") {
        "image/jpeg"
    } else if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        "image/webp"
    } else if data.starts_with(b"\x1A\x45\xDF\xA3") {
        "video/webm"
    } else if data.len() >= 12 && &data[4..8] == b"ftyp" {
        match &data[8..12] {
            b"heic" | b"heix" | b"mif1" | b"msf1" => "image/heic",
            b"avif" => "image/avif",
            b"qt  " => "video/quicktime",
            _ => "video/mp4",
        }
    } else {
        return said.map(|s| s.to_ascii_lowercase()).filter(|s| s.starts_with("image/") || s.starts_with("video/"));
    };
    Some(t.into())
}

/// The framing sent with the form, kept within bounds.
fn framing(x: &str, y: &str, zoom: &str) -> (f64, f64, f64) {
    let num = |s: &str, lo: f64, hi: f64, d: f64| s.trim().parse::<f64>().ok().filter(|v| v.is_finite()).map_or(d, |v| v.clamp(lo, hi));
    (num(x, 0.0, 1.0, 0.5), num(y, 0.0, 1.0, 0.5), num(zoom, 1.0, 4.0, 1.0))
}

pub async fn page_view(State(app): St, headers: HeaderMap, Query(m): Query<Msg>) -> Response {
    guard!(app, headers);
    let l = look(&app);
    let d = Look::default();
    let media = l.media.as_ref().map(|m| json!({ "url": background_url(m), "type": m.ctype, "x": m.x, "y": m.y, "zoom": m.zoom }));
    let snooze_label = |m: u32| if m == 60 { "1 h".to_string() } else { format!("{m} min") };
    page("Alarm screen", "/alarm-screen", html! {
        style { (PreEscaped(CSS)) }
        h1 { "Alarm screen" }
        p.muted { "How alarms look on valet's Android app (those of the " a href="/patterns" { "patterns" } " set to " i { "Ring like an alarm" } "), the same for every alarm. The phone picks changes up at once when saved here in the app, else within a few hours." }
        (flash(&m))
        form #look.card method="post" action="/alarm-screen" enctype="multipart/form-data" data-media=(media.map(|m| m.to_string()).unwrap_or_default()) {
            div.ring-editor {
                div #phone.ring-phone title="Drag to choose what shows" {
                    div.ring-bg {}
                    div.ring-dim {}
                    div.ring-fg {
                        div.ring-middle {
                            div.ring-label { "Today · 14:30" }
                            div.ring-title { "Team meeting" }
                            div.ring-count { "4:59" }
                            div.ring-caption { "until it starts" }
                        }
                        div.ring-buttons {
                            div.ring-snooze { span.ring-snooze-main { "Snooze " (snooze_label(l.snooze_minutes)) } span.ring-arrow { "▾" } }
                            div.ring-stop { "Stop" }
                        }
                    }
                }
                div.ring-controls {
                    label { "Background" input type="file" name="file" accept="image/*,video/*"; }
                    p.small.muted { "A picture, a GIF or a video (played without sound), up to 60 MB. Drag it on the preview to choose the part that shows; zoom with the slider, the mouse wheel or two fingers. It always fills the screen." }
                    div.ring-framing hidden[l.media.is_none()] {
                        label { "Zoom" input #zoom type="range" name="zoom" min="1" max="4" step="0.01" value=(l.media.as_ref().map_or(1.0, |m| m.zoom)); }
                        input #x type="hidden" name="x" value=(l.media.as_ref().map_or(0.5, |m| m.x));
                        input #y type="hidden" name="y" value=(l.media.as_ref().map_or(0.5, |m| m.y));
                        label { "Darken it" input #dim type="range" name="dim" min="0" max="80" step="5" value=(l.dim); }
                    }
                    @if l.media.is_some() {
                        label.check { input type="checkbox" name="remove" value="1"; " Remove the background" }
                    }
                    div.ring-colors {
                        label { "Stop button" input #stop type="color" name="stop" value=(l.stop); }
                        label { "Snooze button" input #snooze type="color" name="snooze" value=(l.snooze); }
                        label.check { input #glass type="checkbox" name="glass" value="1" checked[l.glass]; " See-through" }
                    }
                    label { "Snooze waits"
                        select #snooze-minutes name="snooze_minutes" {
                            @for m in SNOOZES { option value=(m) selected[m == l.snooze_minutes] { (snooze_label(m)) } }
                        }
                    }
                    p.small.muted { "The ▾ next to Snooze lists the other lengths: 1, 2, 3, 5, 10, 20, 30, 45 minutes or 1 hour." }
                    div.ring-actions {
                        button type="submit" { "Save" }
                        @if l != d {
                            button.plain type="submit" name="reset" value="1" formnovalidate onclick="return confirm('Back to the plain look, without the background?')" { "Back to the default" }
                        }
                    }
                }
            }
        }
        script src=(assets::url("alarm-screen.js")) {}
    })
}

pub async fn save(State(app): St, headers: HeaderMap, mut form: Multipart) -> Response {
    guard!(app, headers);
    let mut f: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut file: Option<(Vec<u8>, Option<String>)> = None;
    loop {
        match form.next_field().await {
            Ok(Some(field)) => {
                let name = field.name().unwrap_or_default().to_string();
                if name == "file" {
                    let said = field.content_type().map(str::to_string);
                    match field.bytes().await {
                        Ok(b) if !b.is_empty() => file = Some((b.to_vec(), said)),
                        Ok(_) => {}
                        Err(e) => return back("/alarm-screen", None, Some(&format!("The file didn't arrive whole ({e}): 60 MB at most."))),
                    }
                } else {
                    f.insert(name, field.text().await.unwrap_or_default());
                }
            }
            Ok(None) => break,
            Err(e) => return back("/alarm-screen", None, Some(&format!("The form didn't arrive whole ({e}): 60 MB at most."))),
        }
    }
    let get = |k: &str| f.get(k).map(String::as_str).unwrap_or_default();
    let before = look(&app);
    if !get("reset").is_empty() {
        let _ = app.store.delete_file(FILE);
        return match app.store.set_setting(SETTING, &serde_json::to_string(&Look::default()).unwrap_or_default()) {
            Ok(()) => back("/alarm-screen", Some("Back to the default look."), None),
            Err(e) => back("/alarm-screen", None, Some(&e.to_string())),
        };
    }
    let d = Look::default();
    let (x, y, zoom) = framing(get("x"), get("y"), get("zoom"));
    let mut l = Look {
        stop: hex_color(get("stop")).unwrap_or(d.stop),
        snooze: hex_color(get("snooze")).unwrap_or(d.snooze),
        glass: !get("glass").is_empty(),
        dim: get("dim").trim().parse::<u8>().map_or(before.dim, |v| v.min(80)),
        snooze_minutes: get("snooze_minutes").trim().parse().ok().filter(|m| SNOOZES.contains(m)).unwrap_or(d.snooze_minutes),
        media: before.media.clone().map(|m| Media { x, y, zoom, ..m }),
    };
    if let Some((data, said)) = file {
        if data.len() > MAX_BYTES {
            return back("/alarm-screen", None, Some("That file is over 60 MB."));
        }
        let Some(ctype) = media_type(&data, said.as_deref()) else {
            return back("/alarm-screen", None, Some("That isn't a picture or a video."));
        };
        if let Err(e) = app.store.set_file(FILE, &ctype, &data) {
            return back("/alarm-screen", None, Some(&e.to_string()));
        }
        // A new version: the app fetches it again.
        let v = chrono::Utc::now().timestamp_millis().max(before.media.as_ref().map_or(0, |m| m.v + 1));
        l.media = Some(Media { ctype, v, x, y, zoom });
    } else if !get("remove").is_empty() {
        let _ = app.store.delete_file(FILE);
        l.media = None;
    }
    match app.store.set_setting(SETTING, &serde_json::to_string(&l).unwrap_or_default()) {
        Ok(()) => back("/alarm-screen", Some("Saved."), None),
        Err(e) => back("/alarm-screen", None, Some(&e.to_string())),
    }
}

/// The background, for the preview and the app. Ranges are served, as
/// Safari asks them to play a video.
pub async fn background(State(app): St, headers: HeaderMap) -> Response {
    if !authed(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some((ctype, data)) = app.store.file(FILE) else { return StatusCode::NOT_FOUND.into_response() };
    let len = data.len();
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok()).and_then(|r| byte_range(r, len));
    let b = Response::builder()
        .header(header::CONTENT_TYPE, ctype)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "private, max-age=31536000")
        .header("X-Content-Type-Options", "nosniff")
        .header("Content-Security-Policy", "sandbox; default-src 'none'");
    match range {
        Some((a, z)) => b
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, format!("bytes {a}-{z}/{len}"))
            .body(Body::from(data[a..=z].to_vec()))
            .unwrap(),
        None => b.body(Body::from(data)).unwrap(),
    }
}

/// One range of `bytes=a-b`, `bytes=a-` or `bytes=-n`, within `len`.
fn byte_range(h: &str, len: usize) -> Option<(usize, usize)> {
    let (a, z) = h.trim().strip_prefix("bytes=")?.split(',').next()?.trim().split_once('-')?;
    if len == 0 {
        return None;
    }
    let (a, z) = match (a.trim(), z.trim()) {
        ("", n) => (len.saturating_sub(n.parse::<usize>().ok()?), len - 1),
        (a, "") => (a.parse().ok()?, len - 1),
        (a, z) => (a.parse().ok()?, z.parse::<usize>().ok()?.min(len - 1)),
    };
    (a <= z && a < len).then_some((a, z))
}

const CSS: &str = r#"
.ring-editor { display:flex; gap:24px; flex-wrap:wrap; align-items:flex-start; }
.ring-phone { position:relative; width:260px; aspect-ratio:9/19.5; border-radius:28px; overflow:hidden; flex:none;
  background:linear-gradient(180deg, #172554, #0c0a09); border:6px solid #0c0a09; box-shadow:0 8px 30px rgb(0 0 0 / .25);
  touch-action:none; cursor:grab; user-select:none; color:#fff; }
.ring-phone.dragging { cursor:grabbing; }
.ring-bg { position:absolute; inset:0; overflow:hidden; }
.ring-bg > * { position:absolute; left:0; top:0; max-width:none; pointer-events:none; transform-origin:0 0; }
.ring-dim { position:absolute; inset:0; background:#000; opacity:0; pointer-events:none; }
.ring-fg { position:absolute; inset:0; display:flex; flex-direction:column; padding:44px 16px 20px; pointer-events:none;
  font-family:system-ui, sans-serif; text-align:center; }
.ring-phone.with-bg .ring-fg { text-shadow:0 1px 6px rgb(0 0 0 / .6); }
.ring-middle { flex:1; display:flex; flex-direction:column; justify-content:center; }
.ring-label { color:#60a5fa; font-size:10px; letter-spacing:.12em; text-transform:uppercase; font-weight:500; }
.ring-title { font-size:19px; padding:6px 0 22px; }
.ring-count { font-size:52px; font-weight:300; line-height:1.1; font-variant-numeric:tabular-nums; }
.ring-caption { color:#a8a29e; font-size:11px; }
.ring-buttons { display:flex; gap:8px; height:40px; text-shadow:none; }
.ring-snooze, .ring-stop { flex:1; border-radius:20px; display:flex; align-items:center; justify-content:center; font-size:11.5px; font-weight:500; overflow:hidden; white-space:nowrap; }
.ring-snooze { flex:1.25; }
.ring-snooze-main { flex:1; overflow:hidden; text-overflow:ellipsis; padding:0 4px; }
.ring-arrow { width:26px; align-self:stretch; display:flex; align-items:center; justify-content:center; border-left:1px solid currentColor; border-left-color:color-mix(in srgb, currentColor 30%, transparent); }
.ring-controls { flex:1; min-width:260px; display:flex; flex-direction:column; gap:10px; }
.ring-colors, .ring-actions { display:flex; gap:12px; flex-wrap:wrap; align-items:end; }
.ring-framing { display:flex; flex-direction:column; gap:10px; }
.ring-controls input[type=range] { width:100%; padding:0; }
.ring-controls input[type=color] { width:64px; height:34px; padding:2px; }
label.check { flex-direction:row; align-items:center; gap:6px; color:var(--fg); font-size:14px; }
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_media_by_their_bytes() {
        assert_eq!(media_type(b"GIF89a....", None).as_deref(), Some("image/gif"));
        assert_eq!(media_type(b"\xFF\xD8\xFF\xE0", Some("application/octet-stream")).as_deref(), Some("image/jpeg"));
        assert_eq!(media_type(b"\0\0\0\x18ftypmp42", None).as_deref(), Some("video/mp4"));
        assert_eq!(media_type(b"\0\0\0\x18ftypheic", None).as_deref(), Some("image/heic"));
        assert_eq!(media_type(b"%PDF-1.4", Some("application/pdf")), None);
        assert_eq!(media_type(b"????", Some("video/x-matroska")).as_deref(), Some("video/x-matroska"));
    }

    #[test]
    fn ranges() {
        assert_eq!(byte_range("bytes=0-1", 10), Some((0, 1)));
        assert_eq!(byte_range("bytes=4-", 10), Some((4, 9)));
        assert_eq!(byte_range("bytes=-3", 10), Some((7, 9)));
        assert_eq!(byte_range("bytes=0-99", 10), Some((0, 9)));
        assert_eq!(byte_range("bytes=10-", 10), None);
        assert_eq!(byte_range("items=0-1", 10), None);
    }

    #[test]
    fn framing_stays_in_bounds() {
        assert_eq!(framing("0.25", "2", "9"), (0.25, 1.0, 4.0));
        assert_eq!(framing("", "NaN", "0.5"), (0.5, 0.5, 1.0));
    }

    #[test]
    fn old_or_partial_settings_read() {
        let l: Look = serde_json::from_str(r##"{"stop":"#ff0000"}"##).unwrap();
        assert_eq!(l.stop, "#ff0000");
        assert_eq!(l.snooze_minutes, 10);
        assert!(l.media.is_none());
    }
}
