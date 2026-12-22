//! Meeting invitations found in incoming mail (iMIP): a REQUEST lands in the
//! calendar (the event's own if it is already there, otherwise
//! "Invitations"), a CANCEL marks it cancelled. Either can be about one
//! occurrence of a series (a RECURRENCE-ID and no series): the others stay
//! as they are. Answering, from valet's web page or in a calendar app,
//! emails the organizer an iTIP REPLY from the account it came to.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use anyhow::{Context, Result};

use crate::App;
use crate::accounts::{self, Account};
use crate::calendar::{self, When};
use crate::ical::{self, Component, Property, mailto};
use crate::mailstore::{Invite, NewInvite, now};
use crate::store::{Object, name_for_uid};

pub const CALENDAR: &str = "invitations";

/// A calendar part: an `.ics`, whether an invitation or not.
pub fn is_calendar(p: &mail_parser::MessagePart) -> bool {
    use mail_parser::MimeHeaders;
    p.content_type().is_some_and(|ct| {
        let t = format!("{}/{}", ct.ctype(), ct.subtype().unwrap_or("")).to_ascii_lowercase();
        t == "text/calendar" || t == "application/ics"
    })
}

/// The text of the message's calendar parts.
pub fn calendar_texts(m: &mail_parser::Message) -> Vec<String> {
    m.parts
        .iter()
        .filter(|p| is_calendar(p))
        .filter_map(|p| match &p.body {
            mail_parser::PartType::Text(t) => Some(t.to_string()),
            mail_parser::PartType::Binary(b) | mail_parser::PartType::InlineBinary(b) => Some(String::from_utf8_lossy(b).into_owned()),
            _ => None,
        })
        .collect()
}

/// Whether the message invites to an event (a calendar part with METHOD:REQUEST,
/// not an answer, a cancellation, or an event just shared).
pub fn is_invitation(m: &mail_parser::Message) -> bool {
    calendar_texts(m).iter().any(|t| {
        ical::parse(t).ok().and_then(|mut c| c.pop()).is_some_and(|c| c.value("METHOD").is_some_and(|v| v.eq_ignore_ascii_case("REQUEST")))
    })
}

fn calendar_parts(raw: &[u8]) -> Vec<String> {
    let Some(m) = mail_parser::MessageParser::default().parse(raw) else { return vec![] };
    calendar_texts(&m)
}

fn master(cal: &Component) -> Option<&Component> {
    let mut ev = cal.children.iter().filter(|c| c.name == "VEVENT");
    let first = ev.clone().next();
    ev.find(|e| e.prop("RECURRENCE-ID").is_none()).or(first)
}

/// The occurrence of a series an invitation is about (`When::key`), or ''
/// when it is about the event itself.
pub fn occurrence(ics: &str) -> String {
    ical::parse(ics).ok().and_then(|mut c| c.pop()).map(|c| occurrence_in(&c)).unwrap_or_default()
}

fn occurrence_in(cal: &Component) -> String {
    if calendar::has_series(cal) {
        return String::new();
    }
    master(cal).and_then(calendar::occurrence_of).map(When::key).unwrap_or_default()
}

/// When an invitation was written (its DTSTAMP, in UTC, so it sorts).
pub fn stamped(ics: &str) -> String {
    ical::parse(ics).ok().and_then(|mut c| c.pop()).and_then(|c| master(&c).and_then(|e| e.value("DTSTAMP").map(str::to_string))).unwrap_or_default()
}

fn set_status(ev: &mut Component, status: &str) {
    ev.props.retain(|p| p.name != "STATUS");
    ev.push("STATUS", status);
}

/// The event `stored` once what came (`cal`) is said of it: the series in a
/// new version keeps what was said of its occurrences; an occurrence moved,
/// changed or called off leaves the others alone. `None`: nothing to keep.
fn apply(stored: Option<Component>, method: &str, mut cal: Component) -> Option<Component> {
    let zones = |from: &Component, to: &mut Component| {
        for z in from.children.iter().filter(|c| c.name == "VTIMEZONE") {
            if !to.children.iter().any(|c| c.name == "VTIMEZONE" && c.value("TZID") == z.value("TZID")) {
                to.children.insert(0, z.clone());
            }
        }
    };
    let cancel = method == "CANCEL";
    if calendar::has_series(&cal) {
        if cancel {
            let mut s = stored?;
            s.children.iter_mut().filter(|c| c.name == "VEVENT").for_each(|e| set_status(e, "CANCELLED"));
            return Some(s);
        }
        if let Some(old) = stored {
            calendar::keep_occurrences(&old, &mut cal);
            zones(&old, &mut cal);
        }
        return Some(cal);
    }
    let Some(mut s) = stored else { return (!cancel).then_some(cal) };
    zones(&cal, &mut s);
    for ev in cal.children.into_iter().filter(|c| c.name == "VEVENT") {
        let Some(w) = calendar::occurrence_of(&ev) else { continue };
        if !cancel {
            calendar::set_occurrence(&mut s, ev);
        } else if !calendar::skip(&mut s, w, true) && !calendar::has_series(&s) {
            s.children.iter_mut().filter(|e| e.name == "VEVENT" && calendar::occurrence_of(e) == Some(w)).for_each(|e| set_status(e, "CANCELLED"));
        }
    }
    Some(s)
}

/// An event made again from all that came for it: the latest series, then
/// what was said of its occurrences.
fn assemble(mut came: Vec<Came>) -> Option<Component> {
    came.sort_by(|a, b| (!a.occurrence.is_empty(), a.sequence, &a.stamp).cmp(&(!b.occurrence.is_empty(), b.sequence, &b.stamp)));
    let mut event: Option<Component> = None;
    for c in came {
        // An occurrence the series no longer has.
        if let (Some(e), Some(w)) = (&event, When::from_key(&c.occurrence))
            && calendar::has_series(e)
            && !calendar::has_occurrence(e, w)
        {
            continue;
        }
        event = apply(event, &c.method, c.cal);
    }
    event
}

/// One thing that came for an event.
struct Came {
    occurrence: String,
    sequence: i64,
    stamp: String,
    method: String,
    cal: Component,
}

impl Came {
    fn read(text: &str) -> Option<(String, Came)> {
        let mut cal = ical::parse(text).ok()?.pop()?;
        let method = cal.value("METHOD").unwrap_or("").to_ascii_uppercase();
        if method != "REQUEST" && method != "CANCEL" {
            return None;
        }
        let ev = master(&cal)?;
        let uid = ev.value("UID")?.to_string();
        let sequence = ev.value("SEQUENCE").and_then(|s| s.parse().ok()).unwrap_or(0);
        let stamp = ev.value("DTSTAMP").unwrap_or("").to_string();
        cal.props.retain(|p| p.name != "METHOD");
        Some((uid, Came { occurrence: occurrence_in(&cal), sequence, stamp, method, cal }))
    }
}

/// The event `inv` is about, as valet's record of what came to that account
/// has it: no METHOD, moved occurrences in place.
pub fn assembled(app: &App, inv: &Invite) -> Option<Component> {
    let rows = app.mail.invites_of(&inv.uid);
    assemble(rows.iter().filter(|r| r.account == inv.account).filter_map(|r| Came::read(&r.ics)).map(|(_, c)| c).collect())
}

/// Handles the invitations in a message that just arrived in `acc`'s inbox.
pub fn from_mail(app: &App, acc: &Account, raw: &[u8]) {
    let message = crate::mailstore::message_id(raw);
    for text in calendar_parts(raw) {
        if let Err(e) = handle(app, acc, &text, &message) {
            tracing::info!(account = %acc.id, "invitation not handled: {e:#}");
        }
    }
}

fn handle(app: &App, acc: &Account, text: &str, message: &str) -> Result<()> {
    let mut cals = ical::parse(text)?;
    let mut cal = cals.pop().context("no VCALENDAR")?;
    let method = cal.value("METHOD").unwrap_or("").to_ascii_uppercase();
    if method != "REQUEST" && method != "CANCEL" {
        return Ok(());
    }
    let ev = master(&cal).context("no VEVENT")?;
    let uid = ev.value("UID").context("no UID")?.to_string();
    let sequence: i64 = ev.value("SEQUENCE").and_then(|s| s.parse().ok()).unwrap_or(0);
    let dtstart = ev.value("DTSTART").unwrap_or("").to_string();
    let recurring = ev.prop("RRULE").is_some();
    if !recurring && dtstart.get(..8).is_some_and(|d| d < crate::util::today().as_str()) {
        return Ok(());
    }
    let occurrence = occurrence_in(&cal);
    // Mail can come in out of order (older mail is fetched newest first):
    // what a later version or a cancellation already said stands.
    if app.mail.invite_superseded(&acc.id, &uid, &occurrence, &method, sequence) {
        return Ok(());
    }
    let summary = ev.value("SUMMARY").unwrap_or("").to_string();
    let organizer = ev.value("ORGANIZER").map(mailto).unwrap_or_default();
    let new = NewInvite {
        account: &acc.id,
        uid: &uid,
        occurrence: &occurrence,
        method: &method,
        sequence,
        summary: &summary,
        organizer: &organizer,
        dtstart: &dtstart,
        ics: text,
        message,
    };
    if !app.mail.add_invite(&new)? {
        return Ok(());
    }
    cal.props.retain(|p| p.name != "METHOD");
    let store = &app.store;
    let existing = store.find_uid(&uid);
    // Ignored before (here or in another account), so off the calendar: a
    // new version stays ignored, off it too.
    if method == "REQUEST" && existing.is_none() && app.mail.keep_ignored(&acc.id, &uid, &occurrence, sequence) {
        return Ok(());
    }
    let stored = match &existing {
        Some(o) => Some(ical::parse(&o.data)?.pop().context("stored event")?),
        None => None,
    };
    // An update keeps the answer already given (one to a single occurrence
    // isn't one to its series).
    if method == "REQUEST"
        && let Some(old) = stored.as_ref().filter(|old| !occurrence.is_empty() || calendar::has_series(old))
        && let Some(old_ev) = master(old)
    {
        let mine: Vec<&Property> = old_ev.props.iter().filter(|p| p.name == "ATTENDEE" && is_me(app, acc, &p.value)).collect();
        for e in cal.children.iter_mut().filter(|c| c.name == "VEVENT") {
            for p in e.props.iter_mut().filter(|p| p.name == "ATTENDEE") {
                if let Some(m) = mine.iter().find(|m| mailto(&m.value).eq_ignore_ascii_case(&mailto(&p.value))) {
                    p.params = m.params.clone();
                }
            }
        }
    }
    let Some(cal) = apply(stored, &method, cal) else { return Ok(()) };
    let (calendar, name) = match existing {
        Some(o) => (o.calendar, o.name),
        None => {
            if store.calendar(CALENDAR).is_none() {
                store.create_calendar(CALENDAR, "Invitations", Some("#f59e0b"))?;
            }
            (CALENDAR.to_string(), name_for_uid(&uid))
        }
    };
    store.put_object(&calendar, &name, &cal.to_ics(), false).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    Ok(())
}

/// Once: finds the mail the invitations recorded before valet kept it came
/// in, a stored message with a calendar part of the same event and version.
pub fn find_mails(app: &App) {
    if !app.mail.first_time("invite_mails") || !app.mail.invites_without_mail() {
        return;
    }
    let mut found = 0;
    for (account, message, blob) in app.mail.account_rows(i64::MIN) {
        let Some(raw) = app.mail.blob(&blob) else { continue };
        if !raw.windows(8).any(|w| w.eq_ignore_ascii_case(b"calendar")) && !raw.windows(4).any(|w| w.eq_ignore_ascii_case(b"/ics")) {
            continue;
        }
        for text in calendar_parts(&raw) {
            let Some(cal) = ical::parse(&text).ok().and_then(|mut c| c.pop()) else { continue };
            let method = cal.value("METHOD").unwrap_or("").to_ascii_uppercase();
            let Some(ev) = master(&cal) else { continue };
            let Some(uid) = ev.value("UID") else { continue };
            let sequence: i64 = ev.value("SEQUENCE").and_then(|s| s.parse().ok()).unwrap_or(0);
            found += app.mail.set_invite_mail(&account, uid, &occurrence_in(&cal), &method, sequence, &message).unwrap_or(0);
        }
    }
    tracing::info!("found the mail of {found} past invitations");
}

fn is_me(app: &App, acc: &Account, value: &str) -> bool {
    let a = mailto(value);
    acc.sends_as(&a) || app.addresses().iter().any(|x| x.eq_ignore_ascii_case(&a))
}

/// Writes the answer of `me` in an event.
fn set_answer(ev: &mut Component, me: &str, partstat: &str) {
    for p in ev.props.iter_mut().filter(|p| p.name == "ATTENDEE" && mailto(&p.value).eq_ignore_ascii_case(me)) {
        let others: String = p
            .params
            .split(';')
            .filter(|s| !s.is_empty() && !s.to_ascii_uppercase().starts_with("PARTSTAT=") && !s.to_ascii_uppercase().starts_with("RSVP="))
            .map(|s| format!(";{s}"))
            .collect();
        p.params = format!("{others};PARTSTAT={partstat}");
    }
}

/// The address of mine an invitation come to `acc` is for.
fn invited(app: &App, acc: &Account, ev: &Component) -> String {
    ev.props.iter().find(|p| p.name == "ATTENDEE" && is_me(app, acc, &p.value)).map(|p| mailto(&p.value)).unwrap_or_else(|| acc.address.clone())
}

/// Emails the organizer the answer to `inv`, from the account it came to.
async fn tell(app: &App, inv: &Invite, partstat: &str) -> Result<()> {
    if inv.organizer.is_empty() {
        return Ok(());
    }
    let acc = &app.account(&inv.account).context("account gone")?;
    let cal = ical::parse(&inv.ics)?.pop().context("bad invitation")?;
    let ev = master(&cal).context("no VEVENT")?;
    let me = invited(app, acc, ev);
    let mut reply = Component::new("VCALENDAR");
    reply.push("VERSION", "2.0");
    reply.push("PRODID", "-//valet//EN");
    reply.push("METHOD", "REPLY");
    let mut r = Component::new("VEVENT");
    for name in ["UID", "SEQUENCE", "DTSTART", "DTEND", "DURATION", "SUMMARY", "ORGANIZER", "RECURRENCE-ID"] {
        if let Some(p) = ev.prop(name) {
            r.props.push(p.clone());
        }
    }
    r.push("DTSTAMP", &stamp(now()));
    r.props.push(Property { name: "ATTENDEE".into(), params: format!(";PARTSTAT={partstat}"), value: format!("mailto:{me}") });
    reply.children.push(r);
    let ics = reply.to_ics();

    let verb = match partstat {
        "ACCEPTED" => "Accepted",
        "TENTATIVE" => "Tentative",
        _ => "Declined",
    };
    let boundary = format!("valet-{}", uuid::Uuid::new_v4().simple());
    let message = format!(
        "From: {me}\r\nTo: {org}\r\nSubject: {verb}: {subject}\r\nDate: {date}\r\nMessage-ID: <{mid}@valet>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/alternative; boundary=\"{boundary}\"\r\n\r\n\
         --{boundary}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{verb}: {summary}\r\n\
         --{boundary}\r\nContent-Type: text/calendar; charset=utf-8; method=REPLY\r\n\r\n{ics}\
         --{boundary}--\r\n",
        org = inv.organizer,
        subject = crate::smtpd::encode_header(&inv.summary),
        summary = inv.summary,
        date = crate::util::rfc2822(now()),
        mid = uuid::Uuid::new_v4().simple(),
    );
    accounts::send(acc, &app.mail, &me, std::slice::from_ref(&inv.organizer), message.as_bytes()).await
}

/// How long an answer given in a calendar app waits for the app's own email
/// to the organizer before valet sends one: some apps do, most don't.
const APP_REPLIES: i64 = 30;

fn answer_of(ev: &Component, me: &str) -> Option<String> {
    let p = ev.props.iter().find(|p| p.name == "ATTENDEE" && mailto(&p.value).eq_ignore_ascii_case(me))?;
    p.param("PARTSTAT").map(str::to_ascii_uppercase)
}

/// The answers of mine in an event (or a reply), for the invitations that
/// came: each one's latest version, my address there, and the answer.
fn answers<'a>(app: &App, rows: &'a [Invite], cal: &Component) -> Vec<(&'a Invite, String, String)> {
    let mut found = Vec::new();
    for ev in cal.children.iter().filter(|c| c.name == "VEVENT") {
        let key = calendar::occurrence_of(ev).map(When::key).unwrap_or_default();
        let sequence: i64 = ev.value("SEQUENCE").and_then(|s| s.parse().ok()).unwrap_or(i64::MAX);
        for p in ev.props.iter().filter(|p| p.name == "ATTENDEE") {
            let me = mailto(&p.value);
            let Some(answer) = p.param("PARTSTAT").map(str::to_ascii_uppercase).filter(|a| ["ACCEPTED", "TENTATIVE", "DECLINED"].contains(&a.as_str())) else { continue };
            let latest = rows
                .iter()
                .filter(|r| r.method == "REQUEST" && r.occurrence == key)
                .filter_map(|r| Some((r, app.account(&r.account)?)))
                .filter(|(_, acc)| is_me(app, acc, &me))
                .max_by_key(|(r, acc)| (r.sequence, acc.sends_as(&me), r.id));
            // One to an earlier version isn't one to the latest.
            if let Some((inv, _)) = latest.filter(|(r, _)| r.sequence <= sequence) {
                found.push((inv, me, answer));
            }
        }
    }
    found
}

/// A calendar app saved the event `o` (`before`: as it was): an answer it
/// gives to an invitation is one, as if given in valet. The organizer is
/// told in a moment (see `send_replies`); declined, it leaves the calendar.
pub fn answered_in_app(app: &App, before: Option<&str>, o: &Object) -> Result<()> {
    let rows = app.mail.invites_of(&o.uid);
    if rows.is_empty() {
        return Ok(());
    }
    let mut cal = ical::parse(&o.data)?.pop().context("stored event")?;
    let before = before.and_then(|b| ical::parse(b).ok()?.pop());
    let mut skipped = false;
    for (inv, me, answer) in answers(app, &rows, &cal) {
        // What it said before: an app saves the event for other changes too.
        let had = match &before {
            Some(b) => {
                let same = |e: &&Component| e.name == "VEVENT" && calendar::occurrence_of(e).map(When::key).unwrap_or_default() == inv.occurrence;
                b.children.iter().find(same).or_else(|| master(b)).and_then(|e| answer_of(e, &me))
            }
            None => rows.iter().filter(|r| r.occurrence == inv.occurrence).max_by_key(|r| (r.response.is_some(), r.sequence, r.id)).and_then(|r| r.response.clone()),
        };
        // (Declined before and saved again: off the calendar again.)
        if had.as_deref() == Some(answer.as_str()) && (answer != "DECLINED" || before.is_some()) {
            continue;
        }
        if inv.response.as_deref() != Some(answer.as_str()) {
            app.mail.answered(inv.id, &answer, (!inv.organizer.is_empty()).then(|| now() + APP_REPLIES))?;
            tracing::info!(account = %inv.account, "invitation answered in a calendar app: {answer}");
        }
        if answer != "DECLINED" {
            continue;
        }
        match When::from_key(&inv.occurrence).filter(|_| calendar::has_series(&cal)) {
            Some(w) => skipped |= calendar::skip(&mut cal, w, false),
            None => {
                app.store.delete_object(&o.calendar, &o.name)?;
                return Ok(());
            }
        }
    }
    if skipped {
        app.store.put_object(&o.calendar, &o.name, &cal.to_ics(), false).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    }
    Ok(())
}

/// A calendar app emailed its answer to the organizer through valet: valet
/// has none to send. (The app saves the event itself.)
pub fn replied_by_app(app: &App, raw: &[u8]) {
    if !raw.windows(13).any(|w| w.eq_ignore_ascii_case(b"text/calendar")) {
        return;
    }
    for text in calendar_parts(raw) {
        let Some(cal) = ical::parse(&text).ok().and_then(|mut c| c.pop()) else { continue };
        let Some(uid) = master(&cal).and_then(|e| e.value("UID")) else { continue };
        if !cal.value("METHOD").is_some_and(|m| m.eq_ignore_ascii_case("REPLY")) {
            continue;
        }
        for (inv, _, answer) in answers(app, &app.mail.invites_of(uid), &cal) {
            if let Err(e) = app.mail.answered(inv.id, &answer, None) {
                tracing::warn!("answer not recorded: {e:#}");
            }
        }
    }
}

/// Emails the answers given in calendar apps whose time has come. One that
/// can't go is tried again for a day; then the invitation waits again.
pub async fn send_replies(app: &App, now: i64) {
    for (id, answer, since) in app.mail.due_replies(now) {
        let Some(inv) = app.mail.invite(id) else { continue };
        let done = match tell(app, &inv, &answer).await {
            Ok(()) => app.mail.reply_sent(id, &answer),
            Err(e) => {
                let given_up = now - since > 86400;
                tracing::warn!(account = %inv.account, given_up, "answer not sent to the organizer: {e:#}");
                if given_up { app.mail.unanswer(id) } else { Ok(()) }
            }
        };
        if let Err(e) = done {
            tracing::warn!("answer not recorded: {e:#}");
        }
    }
}

pub fn watch_replies(app: Arc<App>) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
            send_replies(&app, now()).await;
        }
    });
}

/// Answers invitation `id` (`ACCEPTED`, `TENTATIVE`, `DECLINED`): emails the
/// organizer, updates the event, and moves it to `calendar` when given. Its
/// alerts follow `pattern` (`None`: automatic), in the calendar it ends in.
/// About one occurrence of a series that is there, only that one is
/// answered (declined: skipped), where the series is.
pub async fn respond(app: &App, id: i64, partstat: &str, calendar: Option<&str>, pattern: Option<i64>) -> Result<()> {
    let inv = app.mail.invite(id).context("no such invitation")?;
    let acc = &app.account(&inv.account).context("account gone")?;
    let cal = ical::parse(&inv.ics)?.pop().context("bad invitation")?;
    let ev = master(&cal).context("no VEVENT")?;
    let me = invited(app, acc, ev);

    tell(app, &inv, partstat).await?;

    // About one occurrence of a series that is there: that one alone.
    if !inv.occurrence.is_empty()
        && let Some(o) = app.store.find_uid(&inv.uid)
        && let Some(mut stored) = ical::parse(&o.data)?.pop().filter(calendar::has_series)
    {
        let w = When::from_key(&inv.occurrence).context("bad invitation")?;
        if partstat == "DECLINED" {
            calendar::skip(&mut stored, w, false);
        } else {
            calendar::unskip(&mut stored, w);
            let there = |s: &Component| s.children.iter().any(|e| e.name == "VEVENT" && calendar::occurrence_of(e) == Some(w));
            if !there(&stored) {
                let mut copy = cal.clone();
                copy.props.retain(|p| p.name != "METHOD");
                stored = apply(Some(stored), "REQUEST", copy).context("bad invitation")?;
            }
            stored.children.iter_mut().filter(|e| e.name == "VEVENT" && calendar::occurrence_of(e) == Some(w)).for_each(|e| set_answer(e, &me, partstat));
        }
        app.store.put_object(&o.calendar, &o.name, &stored.to_ics(), false).map_err(|e| anyhow::anyhow!("{e:?}"))?;
        return app.mail.set_invite_response(id, partstat);
    }

    // Declined, ignored or deleted before, accepted now: back in the
    // calendar, from the invitation, as one just arrived (moved below).
    if partstat != "DECLINED" && app.store.find_uid(&inv.uid).is_none() {
        let mut copy = if inv.occurrence.is_empty() { assembled(app, &inv) } else { None }.unwrap_or_else(|| cal.clone());
        copy.props.retain(|p| p.name != "METHOD");
        if app.store.calendar(CALENDAR).is_none() {
            app.store.create_calendar(CALENDAR, "Invitations", Some("#f59e0b"))?;
        }
        app.store.put_object(CALENDAR, &name_for_uid(&inv.uid), &copy.to_ics(), false).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    }
    // The calendar copy.
    if let Some(o) = app.store.find_uid(&inv.uid) {
        if partstat == "DECLINED" {
            app.store.delete_object(&o.calendar, &o.name)?;
        } else {
            let mut stored = ical::parse(&o.data)?.pop().context("stored event")?;
            // Only occurrences of it were there so far: the series too, now.
            if inv.occurrence.is_empty() && !calendar::has_series(&stored) {
                let mut copy = cal.clone();
                copy.props.retain(|p| p.name != "METHOD");
                stored = apply(Some(stored), "REQUEST", copy).context("bad invitation")?;
            }
            stored.children.iter_mut().filter(|c| c.name == "VEVENT").for_each(|e| set_answer(e, &me, partstat));
            // Chosen before (moving would lose it), or now.
            let had = app.store.choice(&o.calendar, &o.uid);
            let target = calendar.filter(|c| *c != o.calendar && app.store.calendar(c).is_some());
            let landed = match target {
                Some(t) => {
                    app.store.put_object(t, &o.name, &stored.to_ics(), false).map_err(|e| anyhow::anyhow!("{e:?}"))?;
                    app.store.delete_object(&o.calendar, &o.name)?;
                    t
                }
                None => {
                    app.store.put_object(&o.calendar, &o.name, &stored.to_ics(), false).map_err(|e| anyhow::anyhow!("{e:?}"))?;
                    o.calendar.as_str()
                }
            };
            let pattern = pattern.filter(|p| app.store.patterns().iter().any(|x| x.id == *p));
            if pattern.is_some() || had.is_some() {
                app.store.set_choice(landed, &o.uid, pattern)?;
            }
        }
    }
    app.mail.set_invite_response(id, partstat)?;
    Ok(())
}

/// Leaves the invitation unanswered for good: the organizer isn't told, and
/// the event leaves the Invitations calendar (not one it was put in). It
/// can still be answered later.
pub fn ignore(app: &App, id: i64) -> Result<()> {
    let inv = app.mail.invite(id).context("no such invitation")?;
    if let Some(o) = app.store.find_uid(&inv.uid).filter(|o| o.calendar == CALENDAR) {
        // One occurrence of a series still waiting there: that one only.
        let series = ical::parse(&o.data).ok().and_then(|mut c| c.pop()).filter(calendar::has_series);
        match (When::from_key(&inv.occurrence), series) {
            (Some(w), Some(mut cal)) => {
                if calendar::skip(&mut cal, w, false) {
                    app.store.put_object(&o.calendar, &o.name, &cal.to_ics(), false).map_err(|e| anyhow::anyhow!("{e:?}"))?;
                }
            }
            _ => {
                app.store.delete_object(&o.calendar, &o.name)?;
            }
        }
    }
    app.mail.set_invite_response(id, "IGNORED")
}

/// Takes one occurrence of a series off the calendar (`off`), or puts it
/// back: the others stay, and nobody is told.
pub fn skip(app: &App, calendar: &str, name: &str, w: When, off: bool) -> Result<()> {
    let o = app.store.object(calendar, name).context("that event is gone")?;
    let mut cal = ical::parse(&o.data)?.pop().context("that event can't be read")?;
    let done = if off { calendar::skip(&mut cal, w, false) } else { calendar::unskip(&mut cal, w) };
    anyhow::ensure!(done, if off { "that event has no such occurrence" } else { "that occurrence isn't skipped" });
    app.store.put_object(&o.calendar, &o.name, &cal.to_ics(), false).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    Ok(())
}

/// The invitations still to answer: of each event (and of each occurrence
/// changed alone) the latest version, unless it was answered, in any account
/// it came to, or called off since.
pub fn open(app: &App, all: &[Invite]) -> HashSet<i64> {
    let mut latest: HashMap<(&str, &str), (&Invite, bool)> = HashMap::new();
    for i in all {
        let answered = i.response.is_some();
        latest
            .entry((&i.uid, &i.occurrence))
            .and_modify(|(had, done)| match (i.sequence, i.id).cmp(&(had.sequence, had.id)) {
                std::cmp::Ordering::Greater => {
                    *done = answered || (*done && had.sequence == i.sequence);
                    *had = i;
                }
                _ => *done |= answered && had.sequence == i.sequence,
            })
            .or_insert((i, answered));
    }
    latest
        .into_values()
        .filter(|(i, done)| !done && !app.mail.invite_superseded(&i.account, &i.uid, &i.occurrence, "REQUEST", i.sequence))
        .map(|(i, _)| i.id)
        .collect()
}

/// When an invitation's event next happens, from today on: its own start,
/// or, for one that repeats, the next time.
pub fn next(i: &Invite) -> Option<When> {
    let today = crate::util::today();
    let to_come = i.dtstart.get(..8).is_some_and(|d| d >= today.as_str());
    // (Time zones have an RRULE too: those that don't repeat are read as well.)
    if !to_come && !i.ics.contains("RRULE") && !i.ics.contains("RDATE") {
        return None;
    }
    let tz = calendar::default_zone();
    calendar::next(&i.ics, calendar::midnight(tz, chrono::Utc::now().with_timezone(&tz).date_naive()))
}

/// Once: makes again the series a change to one occurrence had replaced, or
/// called off whole, from what came for them (valet's record, and the mails:
/// of two changes with the same sequence only one was recorded). Only those
/// accepted, or still in Invitations.
pub fn mend_series(app: &App) {
    if !app.mail.first_time("mend_series") {
        return;
    }
    let mut broken: HashMap<String, Vec<Invite>> = HashMap::new();
    for o in app.store.all_objects() {
        let Some(cal) = ical::parse(&o.data).ok().and_then(|mut c| c.pop()) else { continue };
        let rows = app.mail.invites_of(&o.uid);
        if is_broken(&o.calendar, &cal, &rows) {
            broken.insert(o.uid.clone(), rows);
        }
    }
    if broken.is_empty() {
        return;
    }
    let mut came: HashMap<String, Vec<Came>> = HashMap::new();
    for rows in broken.values() {
        for (uid, c) in rows.iter().filter_map(|r| Came::read(&r.ics)) {
            came.entry(uid).or_default().push(c);
        }
    }
    // Nothing said of an occurrence is older than its series.
    let first = came.values().flatten().filter(|c| c.occurrence.is_empty()).map(|c| c.stamp.as_str()).min().unwrap_or_default();
    let since = chrono::NaiveDateTime::parse_from_str(first, "%Y%m%dT%H%M%SZ").map_or(i64::MIN, |t| t.and_utc().timestamp() - 2 * 86400);
    let mut seen = HashSet::new();
    for (_, _, blob) in app.mail.account_rows(since) {
        if !seen.insert(blob.clone()) {
            continue;
        }
        let Some(raw) = app.mail.blob(&blob) else { continue };
        if !raw.windows(8).any(|w| w.eq_ignore_ascii_case(b"calendar")) && !raw.windows(4).any(|w| w.eq_ignore_ascii_case(b"/ics")) {
            continue;
        }
        for (uid, c) in calendar_parts(&raw).iter().filter_map(|t| Came::read(t)) {
            if broken.contains_key(&uid) {
                came.entry(uid).or_default().push(c);
            }
        }
    }
    for (uid, came) in came {
        match mend(app, &uid, came) {
            Ok(true) => tracing::info!("made the series {uid} again"),
            Ok(false) => {}
            Err(e) => tracing::warn!("series {uid} not made again: {e:#}"),
        }
    }
}

/// Whether a change to one occurrence stands for the whole series it is of.
fn is_broken(calendar: &str, cal: &Component, rows: &[Invite]) -> bool {
    let series = |method: &str| rows.iter().filter(|r| r.occurrence.is_empty() && r.method == method).max_by_key(|r| (r.sequence, r.id));
    let changed = rows.iter().any(|r| !r.occurrence.is_empty());
    if !changed || series("REQUEST").is_none() || series("CANCEL").is_some() {
        return false;
    }
    let accepted = rows.iter().any(|r| r.occurrence.is_empty() && matches!(r.response.as_deref(), Some("ACCEPTED" | "TENTATIVE")));
    let lost = !calendar::has_series(cal) && (accepted || calendar == CALENDAR);
    let called_off = calendar::has_series(cal) && master(cal).and_then(|e| e.value("STATUS")).is_some_and(|s| s.eq_ignore_ascii_case("CANCELLED"));
    lost || called_off
}

fn mend(app: &App, uid: &str, came: Vec<Came>) -> Result<bool> {
    let Some(o) = app.store.find_uid(uid) else { return Ok(false) };
    let stored = ical::parse(&o.data)?.pop().context("stored event")?;
    let rows = app.mail.invites_of(uid);
    if !is_broken(&o.calendar, &stored, &rows) {
        return Ok(false);
    }
    let mut cal = assemble(came).context("nothing came for it")?;
    // My answers: the series', then those to single occurrences.
    let mut answers: Vec<&Invite> = rows.iter().filter(|r| matches!(r.response.as_deref(), Some("ACCEPTED" | "TENTATIVE" | "DECLINED"))).collect();
    answers.sort_by_key(|r| (!r.occurrence.is_empty(), r.sequence, r.id));
    for r in answers {
        let (Some(acc), Some(answer)) = (app.account(&r.account), r.response.as_deref()) else { continue };
        let slot = When::from_key(&r.occurrence);
        if let (Some(w), "DECLINED") = (slot, answer) {
            calendar::skip(&mut cal, w, false);
            continue;
        }
        for e in cal.children.iter_mut().filter(|e| e.name == "VEVENT" && (slot.is_none() || calendar::occurrence_of(e) == slot)) {
            let me: Vec<String> = e.props.iter().filter(|p| p.name == "ATTENDEE" && is_me(app, &acc, &p.value)).map(|p| mailto(&p.value)).collect();
            me.iter().for_each(|m| set_answer(e, m, answer));
        }
    }
    app.store.put_object(&o.calendar, &o.name, &cal.to_ics(), false).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    Ok(true)
}

/// `20261022T140300Z`.
pub fn stamp(unix: i64) -> String {
    let (y, m, d) = crate::util::civil(unix.div_euclid(86400));
    let s = unix.rem_euclid(86400);
    format!("{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z", s / 3600, s % 3600 / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_calendar_parts() {
        let raw = b"From: o@x.fr\r\nTo: me@b.c\r\nSubject: Invitation\r\nMIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nhi\r\n--b\r\nContent-Type: text/calendar; method=REQUEST; charset=utf-8\r\n\r\nBEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:inv1\r\nDTSTART:20991023T100000Z\r\nSUMMARY:Sync\r\nORGANIZER:mailto:o@x.fr\r\nATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:me@b.c\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n--b--\r\n";
        let parts = calendar_parts(raw);
        assert_eq!(parts.len(), 1);
        assert!(parts[0].contains("UID:inv1"));
        assert_eq!(stamp(20748 * 86400 + 3661), "20261022T010101Z");
    }

    // A weekly meeting (Tuesdays from 5 January 2099, 14:00 in Paris), as Google sends it.
    fn ics(method: &str, body: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:{method}\r\nBEGIN:VEVENT\r\nUID:w@g\r\nSUMMARY:Review\r\n\
             ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:me@b.c\r\n{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
            body.replace('\n', "\r\n")
        )
    }
    fn series(sequence: i64) -> String {
        ics("REQUEST", &format!("SEQUENCE:{sequence}\nDTSTART;TZID=Europe/Paris:20990106T140000\nDTEND;TZID=Europe/Paris:20990106T150000\nRRULE:FREQ=WEEKLY"))
    }
    /// The occurrence of January `day`, moved to `to` at 10:00.
    fn moved(day: u32, to: u32) -> String {
        ics("REQUEST", &format!("SEQUENCE:1\nRECURRENCE-ID;TZID=Europe/Paris:209901{day:02}T140000\nDTSTART;TZID=Europe/Paris:209901{to:02}T100000\nDTEND;TZID=Europe/Paris:209901{to:02}T110000"))
    }
    fn called_off(day: u32) -> String {
        ics("CANCEL", &format!("SEQUENCE:1\nSTATUS:CANCELLED\nRECURRENCE-ID;TZID=Europe/Paris:209901{day:02}T140000\nDTSTART;TZID=Europe/Paris:209901{day:02}T140000"))
    }

    fn app() -> (App, Account) {
        let store = crate::store::Store::memory();
        store.create_calendar("work", "Work", None).unwrap();
        let config = crate::Config { user: "me".into(), password: "a long test password".into(), addresses: vec!["me@b.c".into()] };
        let mail = crate::mailstore::MailStore::memory();
        let acc: Account = serde_json::from_value(serde_json::json!({ "id": "a", "name": "A", "address": "me@b.c", "imap": "x:1", "smtp": "x:1" })).unwrap();
        mail.put_account(&acc).unwrap();
        (App::new(store, config, mail), acc)
    }

    fn span() -> (i64, i64) {
        let day = |d| calendar::midnight(calendar::default_zone(), chrono::NaiveDate::from_ymd_opt(2099, 1, d).unwrap());
        (day(1), day(31))
    }
    /// What January shows: the days on, hollow ones (unanswered) with a `?`.
    fn on(app: &App) -> Vec<String> {
        let (from, to) = span();
        app.store.all_objects().iter().flat_map(|o| calendar::instances(o, from, to, &app.addresses())).map(|i| said(&i)).collect()
    }
    fn off(app: &App) -> Vec<String> {
        let (from, to) = span();
        app.store.all_objects().iter().flat_map(|o| calendar::skipped(o, from, to, &app.addresses())).map(|i| format!("{} {}", said(&i), i.refused.unwrap())).collect()
    }
    fn said(i: &calendar::Instance) -> String {
        let When::At(t) = i.start else { panic!() };
        let t = chrono::DateTime::from_timestamp(t, 0).unwrap().with_timezone(&calendar::default_zone());
        format!("{}{}", t.format("%-d@%H"), if i.unanswered { "?" } else { "" })
    }
    fn row(app: &App, occurrence_day: Option<u32>) -> i64 {
        let want = occurrence_day.map_or(String::new(), |d| occurrence(&moved(d, d)));
        app.mail.invites().iter().filter(|i| i.occurrence == want).map(|i| i.id).max().unwrap()
    }

    #[tokio::test]
    async fn a_change_to_one_occurrence_leaves_the_series() {
        let (app, acc) = app();
        let come = |text: &str| handle(&app, &acc, text, "").unwrap();
        come(&series(0));
        assert_eq!(on(&app), ["6@14?", "13@14?", "20@14?", "27@14?"]);
        respond(&app, row(&app, None), "ACCEPTED", Some("work"), None).await.unwrap();
        assert_eq!(on(&app), ["6@14", "13@14", "20@14", "27@14"]);

        // Two of them moved (the same sequence), one called off.
        come(&moved(13, 15));
        come(&moved(20, 21));
        come(&called_off(27));
        assert_eq!(on(&app), ["6@14", "15@10", "21@10"]);
        assert_eq!(off(&app), ["27@14 called-off"]);
        assert_eq!(app.store.all_objects().len(), 1);
        let all = app.mail.invites();
        assert_eq!(open(&app, &all).len(), 2, "each to answer, the series is");

        // One declined, the other accepted: the series stays where it is.
        respond(&app, row(&app, Some(13)), "DECLINED", None, None).await.unwrap();
        respond(&app, row(&app, Some(20)), "ACCEPTED", Some(CALENDAR), None).await.unwrap();
        assert_eq!(on(&app), ["6@14", "21@10"]);
        assert_eq!(off(&app), ["15@10 skipped", "27@14 called-off"]);
        assert_eq!(app.store.all_objects()[0].calendar, "work");
        assert!(open(&app, &app.mail.invites()).is_empty());

        // A new version of the series keeps all that; one called off is on again.
        come(&series(2));
        assert_eq!((on(&app), off(&app).len()), (vec!["6@14".to_string(), "21@10".into()], 2));
        come(&moved(27, 28).replace("SEQUENCE:1", "SEQUENCE:2"));
        assert_eq!(on(&app), ["6@14", "21@10", "28@10"]);

        // Called off whole.
        come(&series(3).replace("METHOD:REQUEST", "METHOD:CANCEL"));
        let (from, to) = span();
        assert!(calendar::instances(&app.store.all_objects()[0], from, to, &[]).iter().all(|i| i.cancelled));
    }

    #[test]
    fn one_occurrence_skipped_and_put_back() {
        let (app, acc) = app();
        handle(&app, &acc, &moved(13, 15), "").unwrap();
        assert_eq!(on(&app), ["15@10?"], "come before its series");
        handle(&app, &acc, &series(0), "").unwrap();
        assert_eq!(on(&app), ["6@14?", "15@10?", "20@14?", "27@14?"]);

        let o = app.store.all_objects().remove(0);
        let slot = |d| When::from_key(&occurrence(&moved(d, d))).unwrap();
        for d in [13, 20] {
            skip(&app, &o.calendar, &o.name, slot(d), true).unwrap();
        }
        assert_eq!((on(&app), off(&app)), (vec!["6@14?".to_string(), "27@14?".into()], vec!["15@10 skipped".to_string(), "20@14 skipped".into()]));
        let (from, to) = span();
        assert!(calendar::skipped(&app.store.all_objects()[0], from, to, &[]).iter().all(|i| i.end.secs() - i.start.secs() == 3600), "as long as they were");
        let data = app.store.all_objects()[0].data.clone();
        assert!(data.contains("EXDATE;TZID=Europe/Paris:20990120T140000\r\n"), "apps leave it out too: {data}");
        // Moved again by the organizer: still skipped, put back where it is now.
        handle(&app, &acc, &moved(13, 16).replace("SEQUENCE:1", "SEQUENCE:2"), "").unwrap();
        assert_eq!(on(&app), ["6@14?", "27@14?"]);
        for d in [13, 20] {
            skip(&app, &o.calendar, &o.name, slot(d), false).unwrap();
        }
        assert_eq!((on(&app), off(&app).len()), (vec!["6@14?".to_string(), "16@10?".into(), "20@14?".into(), "27@14?".into()], 0));
        assert!(skip(&app, &o.calendar, &o.name, slot(20), false).is_err());
        assert!(skip(&app, &o.calendar, &o.name, slot(21), true).is_err());
        assert!(!app.store.all_objects()[0].data.contains("EXDATE"));
    }

    #[test]
    fn series_a_change_had_replaced_are_made_again() {
        let (app, acc) = app();
        // As it was left before: the row of the series accepted, of one of
        // two moves, and only that one in the calendar.
        for text in [series(0), moved(13, 15)] {
            handle(&app, &acc, &text, "").unwrap();
        }
        app.mail.set_invite_response(row(&app, None), "ACCEPTED").unwrap();
        let lone = moved(13, 15).replace("METHOD:REQUEST\r\n", "");
        let o = app.store.all_objects().remove(0);
        app.store.delete_object(&o.calendar, &o.name).unwrap();
        app.store.put_object("work", &o.name, &lone, false).unwrap();
        assert_eq!(on(&app), ["15@10?"]);
        let boxed = app.mail.remote_mailbox("a", "INBOX", "A/Inbox", "").unwrap();
        let mail = format!("Message-ID: <x@g>\r\nContent-Type: text/calendar; method=REQUEST\r\n\r\n{}", moved(20, 21));
        app.mail.add_fetched(boxed, mail.as_bytes(), &[], 0, 1).unwrap();
        mend_series(&app);
        assert_eq!(on(&app), ["6@14", "15@10", "21@10", "27@14"], "with the move only the mail had");
        assert_eq!(app.store.all_objects()[0].calendar, "work");
    }

    /// The event as a calendar app saves it, answered.
    fn save(app: &App, calendar: &str, change: impl Fn(String) -> String) {
        let o = app.store.all_objects().remove(0);
        app.store.put_object(calendar, &o.name, &change(o.data.clone()), false).unwrap();
        answered_in_app(app, Some(&o.data), &app.store.object(calendar, &o.name).unwrap()).unwrap();
    }
    fn say(answer: &'static str) -> impl Fn(String) -> String {
        move |ics| ["NEEDS-ACTION", "ACCEPTED", "TENTATIVE", "DECLINED"].iter().fold(ics, |s, a| s.replace(&format!("PARTSTAT={a}"), &format!("PARTSTAT={answer}")))
    }

    #[tokio::test]
    async fn an_answer_in_a_calendar_app_is_one() {
        let (app, acc) = app();
        let come = |text: &str| handle(&app, &acc, &text.replace("SUMMARY", "ORGANIZER:mailto:o@x.fr\r\nSUMMARY"), "").unwrap();
        let waiting = || open(&app, &app.mail.invites()).len();
        let due = || app.mail.due_replies(now() + APP_REPLIES).into_iter().map(|(_, a, _)| a).collect::<Vec<_>>();
        come(&series(0));
        save(&app, CALENDAR, |s| s.replace("Review", "Review (room 2)"));
        assert_eq!((waiting(), due().len()), (1, 0), "saved for something else");

        // Accepted, into a calendar of mine: the organizer told a little later.
        save(&app, "work", say("ACCEPTED"));
        assert_eq!((waiting(), app.store.all_objects().len()), (0, 1));
        assert!(app.mail.due_replies(now()).is_empty(), "the app may email it itself");
        assert_eq!(due(), ["ACCEPTED"]);
        assert!(due().is_empty(), "not twice at once");
        app.mail.reply_sent(row(&app, None), "ACCEPTED").unwrap();
        save(&app, "work", |s| s.replace("room 2", "room 3"));
        assert_eq!(app.mail.due_replies(now() + 9999).len(), 0, "the same answer isn't told again");

        // One moved: it alone waits, and is answered; then declined after all.
        come(&moved(13, 15));
        assert_eq!(waiting(), 1);
        save(&app, "work", say("TENTATIVE"));
        assert_eq!((waiting(), due()), (0, vec!["TENTATIVE".to_string(); 2]));
        let only = |ics: String| {
            let at = ics.rfind("PARTSTAT=TENTATIVE").unwrap();
            format!("{}PARTSTAT=DECLINED{}", &ics[..at], &ics[at + 18..])
        };
        save(&app, "work", only);
        assert_eq!((on(&app), off(&app)), (vec!["6@14".to_string(), "20@14".into(), "27@14".into()], vec!["15@10 skipped".to_string()]));
        assert_eq!(due(), ["DECLINED"]);

        // A new version is to be answered again: the old answer, saved late, isn't one.
        come(&series(2));
        save(&app, "work", |s| say("ACCEPTED")(s).replace("SEQUENCE:2", "SEQUENCE:0"));
        assert_eq!((waiting(), due().len()), (1, 0));
        save(&app, "work", |s| say("DECLINED")(s).replace("SEQUENCE:0", "SEQUENCE:2"));
        assert_eq!((waiting(), app.store.all_objects().len()), (0, 0), "declined: off the calendar");
    }

    #[tokio::test]
    async fn an_answer_that_cant_be_told_waits_again() {
        let (app, acc) = app();
        let text = series(0).replace("SUMMARY", "ORGANIZER:mailto:o@x.fr\r\nSUMMARY");
        handle(&app, &acc, &text, "").unwrap();
        // Emailed by the app itself: nothing to send, before or after it saves the event.
        let mail = |answer: &'static str| format!("Content-Type: text/calendar; method=REPLY\r\n\r\n{}", say(answer)(text.replace("METHOD:REQUEST", "METHOD:REPLY")));
        replied_by_app(&app, mail("ACCEPTED").as_bytes());
        save(&app, "work", say("ACCEPTED"));
        assert!(app.mail.due_replies(now() + 9999).is_empty() && open(&app, &app.mail.invites()).is_empty());
        save(&app, "work", say("TENTATIVE"));
        replied_by_app(&app, mail("TENTATIVE").as_bytes());
        assert!(app.mail.due_replies(now() + 9999).is_empty());

        // The server is out of reach: tried again, for a day.
        save(&app, "work", say("ACCEPTED"));
        send_replies(&app, now() + 60).await;
        assert!(open(&app, &app.mail.invites()).is_empty());
        send_replies(&app, now() + 2 * 86400).await;
        assert_eq!(open(&app, &app.mail.invites()).len(), 1);
        assert!(app.mail.due_replies(now() + 9 * 86400).is_empty());
    }

    #[test]
    fn repeating_invitations_wait_while_they_go_on() {
        let (app, acc) = app();
        let begun = |rule: &str| series(0).replace("20990106", "20200107").replace("RRULE:FREQ=WEEKLY", rule);
        handle(&app, &acc, &begun("RRULE:FREQ=WEEKLY"), "").unwrap();
        handle(&app, &acc, &begun("RRULE:FREQ=WEEKLY;COUNT=3").replace("w@g", "over@g"), "").unwrap();
        let all = app.mail.invites();
        let to_come: Vec<(&str, bool)> = all.iter().map(|i| (i.uid.as_str(), next(i).is_some())).collect();
        assert!(to_come.contains(&("w@g", true)) && to_come.contains(&("over@g", false)), "{to_come:?}");
    }
}
