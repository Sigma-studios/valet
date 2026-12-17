//! Notifications of new mail: turning them on in a browser (a Web Push
//! subscription), the devices where they are on, the arrivals valet's
//! Android app asks for, and the latest mail a desktop bar shows.

use axum::Json;
use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use std::collections::HashMap;

use maud::{Markup, PreEscaped, html};
use serde::{Deserialize, Serialize};

use super::agenda::Access;
use super::{St, authed, back};
use crate::notify::{self, Note};
use crate::store::Push;

#[derive(Deserialize)]
pub struct Keys {
    p256dh: String,
    auth: String,
}

/// A browser's `PushSubscription`, as `toJSON()` gives it.
#[derive(Deserialize)]
pub struct Subscription {
    endpoint: String,
    keys: Keys,
}

pub async fn subscribe(State(app): St, headers: HeaderMap, Json(s): Json<Subscription>) -> Response {
    if !authed(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !s.endpoint.starts_with("https://") {
        return (StatusCode::BAD_REQUEST, "push endpoints are https").into_response();
    }
    let agent = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    // Push services want a way to reach whoever sends: the site will do if the user has no address yet.
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()).filter(|o| o.starts_with("https://")) {
        let _ = app.store.set_setting("push_origin", origin);
    }
    let p = Push { endpoint: s.endpoint, p256dh: s.keys.p256dh, auth: s.keys.auth, agent, created: crate::mailstore::now() };
    match app.store.put_push(&p) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub struct Endpoint {
    endpoint: String,
}

pub async fn unsubscribe(State(app): St, headers: HeaderMap, Json(e): Json<Endpoint>) -> Response {
    if !authed(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let _ = app.store.delete_push(&e.endpoint);
    StatusCode::NO_CONTENT.into_response()
}

/// A notification to this device now, to see they work.
pub async fn test(State(app): St, headers: HeaderMap, Json(e): Json<Endpoint>) -> Response {
    if !authed(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(p) = app.store.pushes().into_iter().find(|p| p.endpoint == e.endpoint) else {
        return (StatusCode::NOT_FOUND, "valet doesn't know this device: turn notifications off and on again").into_response();
    };
    let note = Note {
        tag: "test".into(),
        title: "valet".into(),
        body: "Notifications work: new mail shows like this.".into(),
        account: String::new(),
        url: "/settings".into(),
        message: None,
        messages: Vec::new(),
        badge: None,
    };
    match notify::send(&app, &p, &note).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}")).into_response(),
    }
}

/// From the list of devices: stops notifying one.
pub async fn remove(State(app): St, headers: HeaderMap, Form(e): Form<Endpoint>) -> Response {
    if !authed(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match app.store.delete_push(&e.endpoint) {
        Ok(_) => back("/settings", Some("That device won't be notified any more."), None),
        Err(e) => back("/settings", None, Some(&format!("Not removed: {e}"))),
    }
}

#[derive(Deserialize)]
pub struct After {
    after: Option<i64>,
    /// The messages the app's notifications tell of, comma-separated.
    shown: Option<String>,
}

/// For valet's Android app: what came in since arrival `after` (none
/// without it: the app just learns where the list is), and the last
/// arrival's number, to ask from next time. Of the messages `shown`, those
/// no longer new (read, here or elsewhere; moved or deleted) are `gone`: the
/// app takes their notifications away.
pub async fn new_mail(State(app): St, headers: HeaderMap, Query(q): Query<After>) -> Response {
    if !authed(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let last = app.mail.last_arrival();
    let notes = match q.after {
        Some(after) if after < last => notify::notes(&app, &app.mail.arrivals_after(after)),
        _ => Vec::new(),
    };
    Json(serde_json::json!({ "last": last, "notes": notes, "gone": gone(&app, q.shown.as_deref()) })).into_response()
}

/// Of the messages `shown` (ids, comma-separated), those no longer new: their
/// notifications go.
fn gone(app: &crate::App, shown: Option<&str>) -> Vec<i64> {
    let shown: Vec<i64> = shown.unwrap_or("").split(',').filter_map(|s| s.trim().parse().ok()).collect();
    if shown.is_empty() {
        return Vec::new();
    }
    let new = app.mail.still_new();
    shown.into_iter().filter(|id| !new.contains(id)).collect()
}

#[derive(Deserialize)]
pub struct LinkQuery {
    /// Seconds between pings: the phone picks what its network keeps open.
    ping: Option<u64>,
}

/// For valet's Android app, held open so it learns of changes at once rather
/// than by asking (server-sent events): `hello` first, then `changed` with
/// what changed, `alarms` (what its alarms come from), `mail` (mail come into
/// an inbox) and/or `read` (mail that was new is no longer: read, here or
/// elsewhere, moved or deleted); the app then asks as before (alarms.json,
/// new.json). A comment every `ping` seconds keeps the phone's network from
/// dropping the quiet connection (and tells the app it is alive). Ends when
/// valet stops; the app connects again.
pub async fn link(State(app): St, headers: HeaderMap, Query(q): Query<LinkQuery>) -> Response {
    use axum::response::sse::{Event, KeepAlive, Sse};
    use std::convert::Infallible;
    use std::time::Duration;
    use tokio::sync::broadcast::error::RecvError;
    if !authed(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let ping = Duration::from_secs(q.ping.unwrap_or(540).clamp(30, 1800));
    let hello = futures::stream::once(async { Ok::<_, Infallible>(Event::default().event("hello").data("1")) });
    let state = Link {
        alarms: app.store.alarms_changed.subscribe(),
        arrived: app.mail.arrived.subscribe(),
        changed: app.mail.changed.subscribe(),
        stopping: app.stopping.subscribe(),
        new: app.mail.still_new(),
        app,
    };
    let changes = futures::stream::unfold(state, |mut s: Link| async move {
        loop {
            if *s.stopping.borrow() {
                return None;
            }
            // (Lagged: some came; closed: valet stops.)
            let (mut a, mut m, mut c) = tokio::select! {
                r = s.alarms.recv() => match r { Err(RecvError::Closed) => return None, _ => (true, false, false) },
                r = s.arrived.recv() => match r { Err(RecvError::Closed) => return None, _ => (false, true, false) },
                r = s.changed.recv() => match r { Err(RecvError::Closed) => return None, _ => (false, false, true) },
                _ = s.stopping.changed() => return None,
            };
            // Let a burst settle (an import, a sync's messages), then say it once.
            tokio::time::sleep(Duration::from_secs(1)).await;
            a |= drain(&mut s.alarms);
            m |= drain(&mut s.arrived);
            c |= drain(&mut s.changed);
            // Told only when some new mail is no longer, not of every change
            // to the mail, so as not to wake the phone for nothing.
            let mut read = false;
            if c || m {
                let now = s.app.mail.still_new();
                read = s.new.iter().any(|id| !now.contains(id));
                s.new = now;
            }
            let what: Vec<&str> = [(a, "alarms"), (m, "mail"), (read, "read")].into_iter().filter(|(on, _)| *on).map(|(_, w)| w).collect();
            if !what.is_empty() {
                return Some((Ok(Event::default().event("changed").data(what.join(","))), s));
            }
        }
    });
    use futures::StreamExt;
    Sse::new(hello.chain(changes)).keep_alive(KeepAlive::new().interval(ping).text("ping")).into_response()
}

/// What the app's connection listens to, and the mail new when it last looked.
struct Link {
    alarms: tokio::sync::broadcast::Receiver<()>,
    arrived: tokio::sync::broadcast::Receiver<()>,
    changed: tokio::sync::broadcast::Receiver<()>,
    stopping: tokio::sync::watch::Receiver<bool>,
    new: std::collections::HashSet<i64>,
    app: std::sync::Arc<crate::App>,
}

/// Takes what is waiting in `rx`; true if anything was (or was missed).
fn drain(rx: &mut tokio::sync::broadcast::Receiver<()>) -> bool {
    use tokio::sync::broadcast::error::TryRecvError;
    let mut any = false;
    while let Ok(()) | Err(TryRecvError::Lagged(_)) = rx.try_recv() {
        any = true;
    }
    any
}

#[derive(Deserialize)]
pub struct Shown {
    /// The messages a browser's notifications tell of, comma-separated.
    shown: Option<String>,
}

/// The app's badge (on a Mac's Dock, a phone's icon): new mail still unread,
/// and, of the messages `shown`, those `gone` (no longer new), whose
/// notifications the browser closes. A device token works too (as for the
/// agenda), so a desktop bar can show it.
pub async fn badge(State(app): St, headers: HeaderMap, Query(q): Query<Shown>) -> Response {
    if super::agenda::bearer(&app, &headers) == Access::Nothing && !authed(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let body = serde_json::json!({ "badge": app.mail.badge(), "gone": gone(&app, q.shown.as_deref()) });
    ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

/// The messages `recent` gives unless asked, and the most it gives.
const RECENT: usize = 15;
const MAX_RECENT: usize = 50;
/// About how much of a message's text it gives, in characters.
const PREVIEW: usize = 1500;

#[derive(Deserialize)]
pub struct RecentQuery {
    limit: Option<String>,
}

/// One message, as `recent` gives it.
#[derive(Serialize, Debug)]
pub struct Recent {
    /// Its real row (in its account's inbox), as `/msg/<id>` takes it.
    pub id: i64,
    /// Its account's name.
    pub account: String,
    /// The sender's name, or the address when there's none.
    pub from: String,
    pub address: String,
    pub subject: String,
    /// Unix seconds.
    pub date: i64,
    pub unread: bool,
    /// The text, on one line (HTML-only mail turned to text), cut at about
    /// `PREVIEW` characters.
    pub preview: String,
    /// Opens it beside the inbox, as a notification does.
    pub url: String,
}

/// `GET /mail/recent.json?limit=N`: the badge, and the latest messages of
/// the inboxes (what the inbox page lists), newest first, with their text,
/// for a desktop bar to show a sign-in code without opening valet. Logged
/// in, or with a device token let read mail. Reading them here doesn't mark
/// them read.
pub async fn recent(State(app): St, headers: HeaderMap, Query(q): Query<RecentQuery>) -> Response {
    if let Err(no) = super::agenda::reads_mail(&app, &headers) {
        return no;
    }
    let limit = match q.limit.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => RECENT,
        Some(s) => match s.parse::<usize>() {
            Ok(n) if n >= 1 => n.min(MAX_RECENT),
            _ => return (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": format!("limit: {s} is not a number of messages (1 to {MAX_RECENT})") }))).into_response(),
        },
    };
    let messages = recent_mail(&app, limit);
    ([(header::CACHE_CONTROL, "no-store")], Json(serde_json::json!({ "badge": app.mail.badge(), "messages": messages }))).into_response()
}

/// The `limit` latest messages of the inboxes, newest first.
pub fn recent_mail(app: &crate::App, limit: usize) -> Vec<Recent> {
    let inboxes = app.mail.all_inboxes();
    let mut rows = app.mail.messages(inboxes);
    rows.sort_by_key(|m| std::cmp::Reverse((m.date, m.id)));
    let names: HashMap<String, String> = app.accounts().into_iter().map(|a| (a.id, a.name)).collect();
    rows.into_iter()
        .filter_map(|row| {
            let m = app.mail.source(row.clone());
            let raw = app.mail.blob(&m.blob)?;
            let p = mail_parser::MessageParser::default().parse(&raw)?;
            let sender = p.from().and_then(|a| a.first());
            let address = sender.and_then(|a| a.address()).unwrap_or("").trim().to_string();
            let from = sender.and_then(|a| a.name()).map(str::trim).filter(|n| !n.is_empty()).map_or_else(|| address.clone(), str::to_string);
            let text = p.body_text(0).map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
            Some(Recent {
                id: m.id,
                account: app.mail.mailbox(m.mailbox).and_then(|b| b.account).and_then(|a| names.get(&a).cloned()).unwrap_or_default(),
                from,
                address,
                subject: p.subject().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("(no subject)").to_string(),
                date: row.date,
                unread: !m.flags.iter().any(|f| f.eq_ignore_ascii_case("\\Seen")),
                preview: notify::cut(&text, PREVIEW),
                url: format!("/inbox?open={}", row.id),
            })
        })
        .take(limit)
        .collect()
}

/// The settings' part: this device, and every device where notifications are on.
pub fn section(app: &crate::App) -> Markup {
    let pushes = app.store.pushes();
    html! {
        h2 { "Notifications" }
        div.card #push data-key=(notify::public_key(app)) {
            p { "New mail in your inboxes shows as a notification — who it's from, the subject and its first words — on each device where you turn them on." }
            p #push-state.muted { "…" }
            div style="display:flex; gap:8px; flex-wrap:wrap" {
                button type="button" #push-on hidden { "Turn on for this device" }
                button type="button" #push-test hidden { "Send a test" }
                button.plain type="button" #push-off hidden { "Turn off for this device" }
            }
            @if !pushes.is_empty() {
                table.small style="margin-top:12px" {
                    tr { th { "On for" } th { "Since" } th {} }
                    @for p in &pushes {
                        tr data-endpoint=(p.endpoint) {
                            td { (notify::device(&p.agent)) span.this.muted hidden { " (this device)" } }
                            td.muted { (super::at(p.created)) }
                            td { form method="post" action="/push/remove" {
                                input type="hidden" name="endpoint" value=(p.endpoint);
                                button.plain type="submit" { "Remove" }
                            } }
                        }
                    }
                }
            }
        }
        script { (PreEscaped(SCRIPT)) }
    }
}

const SCRIPT: &str = r#"
{
  const box = document.getElementById('push'), state = document.getElementById('push-state');
  const on = document.getElementById('push-on'), off = document.getElementById('push-off'), test = document.getElementById('push-test');
  const say = (text) => { state.textContent = text; };
  const show = (sub) => {
    on.hidden = !!sub; off.hidden = test.hidden = !sub;
    for (const r of box.querySelectorAll('tr[data-endpoint]')) r.querySelector('.this').hidden = !sub || r.dataset.endpoint !== sub.endpoint;
  };
  const post = (url, body) => fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  const key = () => Uint8Array.from(atob(box.dataset.key.replace(/-/g, '+').replace(/_/g, '/')), (c) => c.charCodeAt(0));
  const ios = /iPhone|iPad/.test(navigator.userAgent) && !navigator.standalone;
  if (window.ValetApp) {
    say("valet's Android app tells you of new mail itself: it looks every quarter of an hour or so. Android's settings for the app turn it off (Notifications → New mail).");
  } else if (/ValetDesktop\//.test(navigator.userAgent)) {
    say("valet's desktop app tells you of new mail itself: it looks every minute while it runs. Closing its window keeps it running; Ctrl+Q quits it.");
  } else if (!('serviceWorker' in navigator) || !('PushManager' in window) || !('Notification' in window)) {
    say(ios ? 'On an iPhone or iPad, add valet to the Home Screen first (Share → Add to Home Screen), then turn notifications on from there.' : "This browser can't show notifications from valet.");
  } else {
    navigator.serviceWorker.ready.then(async (reg) => {
      const sub = await reg.pushManager.getSubscription();
      if (Notification.permission === 'denied') say("Notifications are blocked for valet in this browser: allow them in the site's settings, then come back.");
      else say(sub ? 'On for this device.' : 'Off for this device.');
      show(Notification.permission === 'granted' ? sub : null);
    });
    on.addEventListener('click', async () => {
      try {
        if (await Notification.requestPermission() !== 'granted') { say("Notifications weren't allowed: allow them in the site's settings to turn them on."); return; }
        const reg = await navigator.serviceWorker.ready;
        const sub = await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key() });
        const r = await post('/push/subscribe', sub.toJSON());
        if (!r.ok) throw new Error(await r.text());
        localStorage.setItem('valet.push', sub.endpoint);
        location.reload();
      } catch (e) { say(`Not turned on: ${e.message || e}`); }
    });
    off.addEventListener('click', async () => {
      const sub = await (await navigator.serviceWorker.ready).pushManager.getSubscription();
      if (sub) { await post('/push/unsubscribe', { endpoint: sub.endpoint }); await sub.unsubscribe(); }
      localStorage.removeItem('valet.push');
      location.reload();
    });
    test.addEventListener('click', async () => {
      const sub = await (await navigator.serviceWorker.ready).pushManager.getSubscription();
      say('Sending…');
      const r = await post('/push/test', { endpoint: sub.endpoint });
      say(r.ok ? 'Sent: the notification shows in a moment.' : `Not sent: ${await r.text()}`);
    });
  }
}
"#;

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::App;

    const CODE: &str = "From: \"Acme\" <no-reply@acme.test>\r\nTo: me@b.c\r\nSubject: Your sign-in code\r\nMessage-ID: <code@acme>\r\n\r\nHello,\r\n\r\n  Your code   is\r\n\r\n 482913.\r\n";
    const HTML: &str = "From: shop@far.test\r\nSubject: Receipt\r\nMessage-ID: <html@far>\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<html><body><p>Thanks for <b>your order</b></p><p>Total: 12&nbsp;EUR</p></body></html>\r\n";

    /// An account whose inbox has three messages: an old one read, a long
    /// HTML-only one, and the newest, a sign-in code, come in as new mail.
    fn app() -> (Arc<App>, i64) {
        let mail = crate::mailstore::MailStore::memory();
        let json = r#"{"id":"w","name":"Work","address":"me@b.c","imap":"i:993","smtp":"s:465","password":"p"}"#;
        mail.put_account(&serde_json::from_str(json).unwrap()).unwrap();
        let inbox = mail.remote_mailbox("w", "INBOX", "Work/INBOX", "").unwrap();
        let long = format!("From: Ann <ann@x.fr>\r\nSubject: Minutes\r\nMessage-ID: <long@x>\r\n\r\n{}", "word ".repeat(1000));
        mail.add_fetched(inbox, long.as_bytes(), &["\\Seen".into()], 1000, 1).unwrap();
        mail.add_fetched(inbox, HTML.as_bytes(), &[], 2000, 2).unwrap();
        let (code, _) = mail.add_fetched(inbox, CODE.as_bytes(), &[], 3000, 3).unwrap();
        mail.add_arrivals(&[code]).unwrap();
        let config = crate::Config { user: "me".into(), password: "a long test password".into(), addresses: vec!["me@b.c".into()] };
        (Arc::new(App::new(crate::store::Store::memory(), config, mail)), code)
    }

    fn headers(token: Option<&str>) -> HeaderMap {
        let mut h = HeaderMap::new();
        if let Some(t) = token {
            h.insert(header::AUTHORIZATION, format!("Bearer {t}").parse().unwrap());
        }
        h
    }

    async fn json(res: Response) -> (StatusCode, HeaderMap, serde_json::Value) {
        let (status, headers) = (res.status(), res.headers().clone());
        let body = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap();
        (status, headers, serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null))
    }

    async fn get(app: &Arc<App>, token: Option<&str>, limit: Option<&str>) -> (StatusCode, HeaderMap, serde_json::Value) {
        json(recent(State(app.clone()), headers(token), Query(RecentQuery { limit: limit.map(String::from) })).await).await
    }

    #[tokio::test]
    async fn recent_mail_needs_a_token_that_reads_mail() {
        let (app, _) = app();
        let agenda = app.store.create_token("agenda bar", false, 1).unwrap();
        let mail = app.store.create_token("mail bar", true, 1).unwrap();

        let (status, h, _) = get(&app, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(h.contains_key(header::WWW_AUTHENTICATE));
        assert_eq!(get(&app, Some("valet_nope"), None).await.0, StatusCode::UNAUTHORIZED);
        let (status, _, body) = get(&app, Some(&agenda), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body, serde_json::json!({ "error": "this token can't read mail" }));

        // The badge and the agenda still take either token.
        assert_eq!(badge(State(app.clone()), headers(Some(&agenda)), Query(Shown { shown: None })).await.status(), StatusCode::OK);
        assert_eq!(badge(State(app.clone()), headers(Some(&mail)), Query(Shown { shown: None })).await.status(), StatusCode::OK);
        assert_eq!(badge(State(app.clone()), headers(None), Query(Shown { shown: None })).await.status(), StatusCode::UNAUTHORIZED);

        // Turned on, the agenda's token reads mail; turned off, no longer.
        let id = app.store.tokens().iter().find(|t| t.name == "agenda bar").unwrap().id;
        app.store.set_token_mail(id, true).unwrap();
        assert_eq!(get(&app, Some(&agenda), None).await.0, StatusCode::OK);
        app.store.set_token_mail(id, false).unwrap();
        assert_eq!(get(&app, Some(&agenda), None).await.0, StatusCode::FORBIDDEN);

        // Logged in, no token is needed.
        let mut cookie = HeaderMap::new();
        cookie.insert(header::COOKIE, format!("{}={}", super::super::COOKIE, app.config.session()).parse().unwrap());
        let res = recent(State(app.clone()), cookie, Query(RecentQuery { limit: None })).await;
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn recent_mail_newest_first_with_its_text() {
        let (app, code) = app();
        let token = app.store.create_token("bar", true, 1).unwrap();
        let (status, h, body) = get(&app, Some(&token), None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(h[header::CACHE_CONTROL], "no-store");
        assert_eq!(body["badge"], 1);
        let msgs = body["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 3);
        let first = &msgs[0];
        let inbox_row = app.mail.row_in(app.mail.all_inboxes(), code).unwrap();
        assert_eq!(
            first,
            &serde_json::json!({
                "id": code,
                "account": "Work",
                "from": "Acme",
                "address": "no-reply@acme.test",
                "subject": "Your sign-in code",
                "date": 3000,
                "unread": true,
                "preview": "Hello, Your code is 482913.",
                "url": format!("/inbox?open={inbox_row}"),
            })
        );
        // HTML-only mail as text; no name, the address.
        assert_eq!((msgs[1]["from"].as_str(), msgs[1]["address"].as_str()), (Some("shop@far.test"), Some("shop@far.test")));
        let html = msgs[1]["preview"].as_str().unwrap();
        assert!(html.contains("Thanks for your order") && html.contains("Total: 12") && !html.contains('<'), "{html:?}");
        // Long text is cut, read mail says so.
        let long = msgs[2]["preview"].as_str().unwrap();
        assert!(long.ends_with('…') && long.chars().count() <= PREVIEW + 1, "{} chars", long.chars().count());
        assert_eq!((msgs[2]["subject"].as_str(), msgs[2]["unread"].as_bool()), (Some("Minutes"), Some(false)));

        let (_, _, body) = get(&app, Some(&token), Some("1")).await;
        assert_eq!(body["messages"].as_array().unwrap().len(), 1);
        assert_eq!(body["messages"][0]["id"], code);
        assert_eq!(get(&app, Some(&token), Some("500")).await.2["messages"].as_array().unwrap().len(), 3);
        assert_eq!(get(&app, Some(&token), Some("0")).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(get(&app, Some(&token), Some("ten")).await.0, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn reading_recent_mail_marks_nothing_seen() {
        let (app, code) = app();
        let token = app.store.create_token("bar", true, 1).unwrap();
        let flags = |id: i64| app.mail.message(id).unwrap().flags;
        let inbox_row = app.mail.row_in(app.mail.all_inboxes(), code).unwrap();
        let before = (flags(code), flags(inbox_row), app.mail.badge(), app.mail.count(app.mail.all_inboxes()));
        for _ in 0..2 {
            let (status, _, body) = get(&app, Some(&token), None).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["messages"][0]["unread"], true);
        }
        assert_eq!((flags(code), flags(inbox_row), app.mail.badge(), app.mail.count(app.mail.all_inboxes())), before);
        assert!(!flags(code).iter().any(|f| f == "\\Seen"));
        assert_eq!(app.mail.badge(), 1);
        assert_eq!(app.mail.ops("w").len(), 0, "nothing for the provider either");
    }

    #[tokio::test]
    async fn marking_read_takes_a_token_that_reads_mail() {
        let (app, _) = app();
        let agenda = app.store.create_token("agenda bar", false, 1).unwrap();
        let mail = app.store.create_token("mail bar", true, 1).unwrap();
        let (_, _, body) = get(&app, Some(&mail), None).await;
        let id = body["messages"][0]["id"].as_i64().unwrap();
        let seen = |token: Option<&str>| super::super::webmail::mark_seen(State(app.clone()), headers(token), axum::extract::Path(id));
        assert_eq!(seen(None).await.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(seen(Some(&agenda)).await.status(), StatusCode::FORBIDDEN);
        assert_eq!(app.mail.badge(), 1, "refused: still unread");
        assert_eq!(seen(Some(&mail)).await.status(), StatusCode::NO_CONTENT);
        let (_, _, body) = get(&app, Some(&mail), None).await;
        assert_eq!(body["messages"][0]["unread"], false);
        assert_eq!(app.mail.badge(), 0);
    }

    #[tokio::test]
    async fn refresh_takes_a_token_that_reads_mail() {
        // No account: nothing to wait for, it answers at once.
        let config = crate::Config { user: "me".into(), password: "a long test password".into(), addresses: vec![] };
        let app = Arc::new(App::new(crate::store::Store::memory(), config, crate::mailstore::MailStore::memory()));
        let agenda = app.store.create_token("agenda bar", false, 1).unwrap();
        let mail = app.store.create_token("mail bar", true, 1).unwrap();
        let refresh = |token: Option<&str>| super::super::webmail::refresh(State(app.clone()), headers(token), Query(serde_json::from_str("{}").unwrap()));
        assert_eq!(refresh(None).await.status(), StatusCode::UNAUTHORIZED);
        let (status, _, body) = json(refresh(Some(&agenda)).await).await;
        assert_eq!((status, body["error"].as_str()), (StatusCode::FORBIDDEN, Some("this token can't read mail")));
        let (status, _, body) = json(refresh(Some(&mail)).await).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["done"], true);
    }
}
