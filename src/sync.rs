//! One task per account: replays what mail apps changed here, mirrors each
//! provider folder (new messages, flag changes, deletions), then waits in
//! IDLE on the inbox until the provider or valet has something new. With
//! CONDSTORE, a folder that hasn't changed since the last pass costs a SELECT,
//! and one that has, only its changed flags.
//!
//! What the provider refuses, or leaves out as the connection goes, is not
//! taken for gone: valet keeps what it has and asks again later. Once per
//! session, each folder is checked for messages valet should have and
//! doesn't, which are then fetched (see `older`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use async_imap::error::{Error, Result as Answer};
use async_imap::imap_proto::{AttributeValue, MailboxDatum, RequestId, Response, ResponseCode, Status};
use async_imap::types::{Flag, NameAttribute, UnsolicitedResponse};
use tokio::io::AsyncWriteExt;
use tokio::sync::Notify;
use tokio::time::Instant;

use crate::App;
use crate::accounts::{self, Account, Imap};
use crate::mailstore::{Op, Pass, account_path, now};
use crate::{invites, mutf7, notify, util};

pub fn start(app: Arc<App>) {
    for acc in app.accounts() {
        restart(&app, &acc.id);
    }
}

/// (Re)starts the account's sync task, with its current settings; stops it
/// for a retired account.
pub fn restart(app: &Arc<App>, id: &str) {
    let mut syncs = app.syncs.lock().unwrap();
    if let Some(old) = syncs.remove(id) {
        old.abort();
    }
    let Some(acc) = app.account(id).filter(|a| a.retired.is_none()) else { return };
    let app = app.clone();
    let task = tokio::spawn(async move {
        let mut backoff = 15;
        loop {
            // A session only ends in an error; one that got through a pass
            // was a working connection, and the wait starts over.
            let finished = app.mail.passes(&acc.id).finished;
            let Err(e) = session(&app, &acc).await;
            if app.mail.passes(&acc.id).finished > finished {
                backoff = 15;
            }
            let msg = format!("{e:#}");
            tracing::warn!(account = %acc.id, "sync: {msg}");
            app.mail.set_status(&acc.id, false, &msg);
            app.mail.pass(&acc.id, Pass::Fail);
            let waker = app.mail.waker(&acc.id);
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}
                _ = waker.notified() => {}
            }
            backoff = (backoff * 2).min(600);
        }
    });
    syncs.insert(id.to_string(), task.abort_handle());
}

struct Folder {
    remote: String,
    mailbox: i64,
}

/// A folder as its SELECT showed it, at the end of a pass that synced it.
#[derive(Clone, Copy, PartialEq)]
struct Seen {
    exists: u32,
    uid_next: Option<u32>,
    modseq: Option<u64>,
}

/// What a session has looked at, by provider folder.
#[derive(Default)]
struct Looked {
    /// Its last look at each: a session's first pass goes through every
    /// folder's flags.
    seen: HashMap<String, Seen>,
    /// The folders checked for messages missing here: when to look again for
    /// those the provider didn't give, and how long to wait after that; None
    /// when all are here.
    whole: HashMap<String, Option<(Instant, Duration)>>,
}

impl Looked {
    /// Has the folder looked at from the start again.
    fn forget(&mut self, remote: &str) {
        self.seen.remove(remote);
        self.whole.remove(remote);
    }

    /// Whether to look for messages missing here now.
    fn check(&self, remote: &str) -> bool {
        match self.whole.get(remote) {
            None => true,
            Some(None) => false,
            Some(Some((at, _))) => Instant::now() >= *at,
        }
    }

    /// The provider didn't give all it has: asked again after a minute, then
    /// twice as long each time, up to six hours.
    fn again(&mut self, remote: &str) {
        let wait = match self.whole.get(remote) {
            Some(Some((_, wait))) => *wait,
            _ => Duration::from_secs(60),
        };
        self.whole.insert(remote.to_string(), Some((Instant::now() + wait, (wait * 2).min(Duration::from_secs(6 * 3600)))));
    }
}

fn flag_text(f: &Flag) -> Option<String> {
    Some(match f {
        Flag::Seen => "\\Seen".into(),
        Flag::Answered => "\\Answered".into(),
        Flag::Flagged => "\\Flagged".into(),
        Flag::Deleted => "\\Deleted".into(),
        Flag::Draft => "\\Draft".into(),
        Flag::Custom(c) if !c.starts_with('\\') => c.to_string(),
        _ => return None,
    })
}

/// The flag list for an IMAP command, without flags valet can't set.
fn flag_list(flags: &[String]) -> String {
    let f: Vec<&str> = flags.iter().map(String::as_str).filter(|f| !f.eq_ignore_ascii_case("\\Recent")).collect();
    format!("({})", f.join(" "))
}

async fn session(app: &Arc<App>, acc: &Account) -> Result<std::convert::Infallible> {
    let mut s = accounts::imap(acc, &app.mail).await?;
    tracing::info!(account = %acc.id, "logged in");
    let caps = s.capabilities().await?;
    let has_move = caps.has_str("MOVE");
    let has_uidplus = caps.has_str("UIDPLUS");
    let has_idle = caps.has_str("IDLE");
    let condstore = caps.has_str("CONDSTORE");
    let waker = app.mail.waker(&acc.id);
    let mut looked = Looked::default();
    // At most one extra pass in a row for the inbox before IDLE, whatever
    // the provider says, but for new mail.
    let mut again = false;
    // Older mail fetched in this session.
    let mut older_total = 0;
    loop {
        let number = app.mail.pass(&acc.id, Pass::Start);
        let hurry = app.mail.hurried(&acc.id);
        replay(app, acc, &mut s, has_move, has_uidplus, &mut looked).await?;
        let mut folders = folders(app, acc, &mut s).await?;
        // The inbox, then the folders asked for (Refresh, on the folder shown).
        folders.sort_by_key(|f| (f.remote != "INBOX", !hurry.contains(&f.remote)));
        let ahead = folders.iter().take_while(|f| f.remote == "INBOX" || hurry.contains(&f.remote)).count();
        let mut fetched = 0;
        let mut back = Older::default();
        let mut refused = Vec::new();
        let first = app.mail.status(&acc.id).is_none_or(|(ok, _, _)| !ok);
        for (i, f) in folders.iter().enumerate() {
            if i == ahead {
                app.mail.pass(&acc.id, Pass::Ahead(number));
            }
            if first {
                let name = mutf7::decode(&f.remote);
                app.mail.set_status(&acc.id, true, &format!("connected, fetching mail: folder {} of {} ({name}), {fetched} messages so far", i + 1, folders.len()));
            }
            match look(app, acc, &mut s, f, condstore, &mut looked).await {
                Ok((added, o)) => {
                    fetched += added;
                    back.fetched += o.fetched;
                    back.more |= o.more;
                    back.paused |= o.paused;
                }
                // It keeps what it has here until the next pass; the others go on.
                Err(e) if f.remote != "INBOX" && e.downcast_ref().is_some_and(is_refusal) => {
                    let name = mutf7::decode(&f.remote);
                    tracing::warn!(account = %acc.id, folder = name, "not synced this time: {e:#}");
                    refused.push(format!("{name} ({e:#})"));
                }
                Err(e) => return Err(e),
            }
        }
        older_total += back.fetched;
        if ahead == folders.len() {
            app.mail.pass(&acc.id, Pass::Ahead(number));
        }
        let older_note = if back.more {
            format!("; fetching older mail, {older_total} so far")
        } else if back.paused {
            format!("; older mail continues tomorrow (the provider's daily download limit), {older_total} fetched")
        } else {
            String::new()
        };
        let refused_note = if refused.is_empty() { String::new() } else { format!("; not {}: tried again in a few minutes", refused.join(", ")) };
        app.mail.set_status(
            &acc.id,
            true,
            &format!("{} folders in sync{}{older_note}{refused_note}", folders.len() - refused.len(), if fetched > 0 { format!(", {fetched} new") } else { String::new() }),
        );
        app.mail.pass(&acc.id, Pass::Finish(number));
        // Ops queued while syncing go out before waiting; older mail left
        // comes in the next pass.
        if !app.mail.due_ops(&acc.id).is_empty() || back.more {
            continue;
        }
        // Until a refused change can be tried again, if that's sooner.
        let at_most = |secs: u64| Duration::from_secs(app.mail.next_due(&acc.id).map_or(secs, |d| d.min(secs)));
        if !has_idle {
            tokio::select! {
                _ = tokio::time::sleep(at_most(120)) => {}
                _ = waker.notified() => {}
            }
            continue;
        }
        // What came into the inbox since its turn in this pass (IDLE only
        // tells of what comes after it starts) calls for another pass.
        let inbox = select(&mut s, "INBOX", condstore).await?;
        let seen = looked.seen.get("INBOX").copied();
        let came = seen.and_then(|f| f.uid_next).zip(inbox.uid_next).is_some_and(|(before, now)| now > before);
        if came || !again && seen.is_some_and(|f| f != seen_of(&inbox)) {
            again = true;
            continue;
        }
        again = false;
        s = idle(s, inbox.exists, &waker, at_most(9 * 60)).await?;
    }
}

/// Waits for news of the inbox (`exists` messages when it was opened), or of
/// valet (`waker`), at most `limit`: the other folders are looked at then.
/// (async-imap's own limit starts over with
/// each `* OK Still here` some providers send every other minute.)
async fn idle(s: Imap, exists: u32, waker: &Notify, limit: Duration) -> Result<Imap> {
    let told = s.unsolicited_responses.clone();
    while told.try_recv().is_ok() {}
    let mut idle = s.idle();
    idle.init().await?;
    // What came between the two is told before the provider says it waits,
    // where async-imap puts it aside.
    let mut news = false;
    while let Ok(r) = told.try_recv() {
        news |= matches!(r, UnsolicitedResponse::Expunge(_)) || matches!(r, UnsolicitedResponse::Exists(n) if n != exists);
    }
    if !news {
        let (wait, stop) = idle.wait_with_timeout(limit);
        tokio::pin!(wait);
        let mut stop = Some(stop);
        let enough = async {
            tokio::select! {
                _ = waker.notified() => {}
                _ = tokio::time::sleep(limit) => {}
            }
        };
        tokio::select! {
            r = &mut wait => { r?; }
            _ = enough => {
                stop.take();
                wait.await?;
            }
        }
        drop(stop);
    }
    Ok(idle.done().await?)
}

/// Runs a command, giving `each` what the provider answers; an error unless
/// it ends with an OK. (async-imap's own LIST, SEARCH, FETCH, STORE and
/// EXPUNGE end the same on an OK, a refusal and a closed connection: what a
/// refusal left out looked gone.)
async fn ask(s: &mut Imap, command: &str, each: impl FnMut(&Response<'_>) + Send) -> Answer<()> {
    let id = s.run_command(command).await?;
    answers(s, &id, each).await
}

async fn answers(s: &mut Imap, id: &RequestId, mut each: impl FnMut(&Response<'_>) + Send) -> Answer<()> {
    while let Some(r) = s.read_response().await? {
        match r.parsed() {
            Response::Done { tag, status, outcome } if tag == id => {
                let try_create = if matches!(outcome.code, Some(ResponseCode::TryCreate)) { TRY_CREATE } else { "" };
                let said = format!("{try_create}{}", outcome.information.as_deref().unwrap_or("no reason given"));
                return match status {
                    Status::Ok => Ok(()),
                    Status::No => Err(Error::No(said)),
                    _ => Err(Error::Bad(said)),
                };
            }
            r => each(r),
        }
    }
    Err(Error::ConnectionLost)
}

/// Starts a refusal to put a message in a folder that isn't there.
const TRY_CREATE: &str = "[TRYCREATE] ";

/// A folder's name in a command.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
}

async fn search(s: &mut Imap, query: &str) -> Answer<HashSet<u32>> {
    let mut found = HashSet::new();
    ask(s, &format!("UID SEARCH {query}"), |r| {
        if let Response::MailboxData(MailboxDatum::Search(uids)) = r {
            found.extend(uids);
        }
    })
    .await?;
    Ok(found)
}

/// A message, as far as a FETCH tells.
struct Got {
    uid: u32,
    flags: Vec<String>,
    date: Option<i64>,
    body: Option<Vec<u8>>,
}

fn got(r: &Response<'_>) -> Option<Got> {
    let Response::Fetch(_, attrs) = r else { return None };
    let mut g = Got { uid: 0, flags: Vec::new(), date: None, body: None };
    for a in attrs {
        match a {
            AttributeValue::Uid(u) => g.uid = *u,
            AttributeValue::Flags(f) => g.flags = f.iter().filter_map(|f| flag_text(&Flag::from(f.as_ref()))).collect(),
            AttributeValue::InternalDate(d) => g.date = util::parse_imap_datetime(d),
            AttributeValue::BodySection { section: None, data: Some(b), .. } => g.body = Some(b.to_vec()),
            _ => {}
        }
    }
    (g.uid != 0).then_some(g)
}

/// The messages of `set` (`changed`: whose flags did since that MODSEQ), with
/// their flags, when it says them.
async fn flags_of(s: &mut Imap, set: &str, changed: Option<u64>) -> Answer<HashMap<u32, Option<Vec<String>>>> {
    let since = changed.map_or(String::new(), |m| format!(" (CHANGEDSINCE {m})"));
    let mut all = HashMap::new();
    ask(s, &format!("UID FETCH {set} (UID FLAGS){since}"), |r| {
        let Some(g) = got(r) else { return };
        let says = matches!(r, Response::Fetch(_, attrs) if attrs.iter().any(|a| matches!(a, AttributeValue::Flags(_))));
        let flags = all.entry(g.uid).or_insert(None);
        if says {
            *flags = Some(g.flags);
        }
    })
    .await?;
    Ok(all)
}

/// These messages, those the provider gives (with `items`), in order; and
/// whether that's all of them. Refused together, those missing are asked for
/// one at a time (one it can't read holds back the others), until it refuses
/// three in a row.
async fn bodies(s: &mut Imap, uids: &[u32], items: &str) -> Answer<(Vec<Got>, bool)> {
    let mut all: Vec<Got> = Vec::new();
    let set: Vec<String> = uids.iter().map(u32::to_string).collect();
    let take = |all: &mut Vec<Got>, r: &Response<'_>| {
        if let Some(g) = got(r).filter(|g| g.body.is_some() && uids.contains(&g.uid) && !all.iter().any(|h| h.uid == g.uid)) {
            all.push(g);
        }
    };
    match ask(s, &format!("UID FETCH {} ({items})", set.join(",")), |r| take(&mut all, r)).await {
        Err(e) if is_refusal(&e) => {
            tracing::warn!("messages refused: {e}");
            let missing: Vec<u32> = uids.iter().copied().filter(|u| !all.iter().any(|g| g.uid == *u)).collect();
            let mut in_a_row = 0;
            for u in missing.into_iter().filter(|_| uids.len() > 1) {
                match ask(s, &format!("UID FETCH {u} ({items})"), |r| take(&mut all, r)).await {
                    Err(e) if is_refusal(&e) => in_a_row += 1,
                    r => {
                        r?;
                        in_a_row = 0;
                    }
                }
                if in_a_row == 3 {
                    break;
                }
            }
        }
        r => r?,
    }
    all.sort_by_key(|g| uids.iter().position(|u| *u == g.uid));
    let whole = all.len() == uids.len();
    Ok((all, whole))
}

/// A folder's turn in a pass: brought in line, then its older mail. Returns
/// how many new messages, and what was done of the older ones.
async fn look(app: &Arc<App>, acc: &Account, s: &mut Imap, f: &Folder, condstore: bool, looked: &mut Looked) -> Result<(usize, Older)> {
    let (added, now) = sync_folder(app, acc, s, f, condstore, looked).await?;
    let Some(now) = now else { return Ok((added, Older::default())) };
    let o = older(app, acc, s, f, looked).await?;
    looked.seen.insert(f.remote.clone(), now);
    Ok((added, o))
}

/// A folder as LIST shows it.
struct Listed {
    remote: String,
    delim: String,
    special: &'static str,
}

/// None for what isn't a folder of its own: a level of others, and Gmail's
/// views of mail that is in other folders.
fn listed(r: &Response<'_>) -> Option<Listed> {
    let Response::MailboxData(MailboxDatum::List(l)) = r else { return None };
    let has = |a: &NameAttribute| l.name_attributes.iter().any(|x| x == a);
    if has(&NameAttribute::NoSelect) || has(&NameAttribute::All) || has(&NameAttribute::Flagged) {
        return None;
    }
    if l.name_attributes.iter().any(|a| matches!(a, NameAttribute::Extension(e) if e.eq_ignore_ascii_case("\\Important") || e.eq_ignore_ascii_case("\\NonExistent"))) {
        return None;
    }
    let special = [
        (NameAttribute::Sent, "\\Sent"),
        (NameAttribute::Drafts, "\\Drafts"),
        (NameAttribute::Trash, "\\Trash"),
        (NameAttribute::Junk, "\\Junk"),
        (NameAttribute::Archive, "\\Archive"),
    ]
    .iter()
    .find(|(a, _)| has(a))
    .map_or("", |(_, s)| *s);
    let remote = if l.name.eq_ignore_ascii_case("INBOX") { "INBOX".to_string() } else { l.name.to_string() };
    Some(Listed { remote, delim: l.delimiter.as_deref().unwrap_or("/").to_string(), special })
}

/// Lists the provider's folders and makes sure each has a local mailbox. A
/// new account's folders go in the tree as the default tree has them.
async fn folders(app: &App, acc: &Account, s: &mut Imap) -> Result<Vec<Folder>> {
    let known = |app: &App| app.mail.mailboxes().into_iter().filter(|m| m.account.as_deref() == Some(acc.id.as_str())).filter_map(|m| m.remote).collect::<HashSet<_>>();
    let before = known(app);
    let mut names: Vec<Listed> = Vec::new();
    ask(s, "LIST \"\" *", |r| names.extend(listed(r))).await.context("the list of folders")?;
    // Those left out are forgotten here: not on an answer that can't be right.
    ensure!(names.iter().any(|n| n.remote == "INBOX"), "the provider's list of folders came without the inbox");
    let fresh = before.is_empty();
    let mut out = Vec::new();
    let mut keep = Vec::new();
    for Listed { remote, delim, special } in names {
        let decoded = mutf7::decode(&remote);
        if acc.skip.iter().any(|s| s == &decoded) {
            continue;
        }
        let shown = if remote == "INBOX" {
            "Inbox".to_string()
        } else {
            let d = decoded.strip_prefix("[Gmail]").map(|r| r.trim_start_matches(delim.as_str())).unwrap_or(&decoded);
            d.replace(&delim, "/")
        };
        let mailbox = app.mail.remote_mailbox(&acc.id, &remote, &account_path(&acc.name, &shown), special)?;
        keep.push(remote.clone());
        out.push(Folder { remote, mailbox });
    }
    // Nor those made (or renamed) here since the provider was asked.
    keep.extend(known(app).difference(&before).cloned());
    app.mail.prune_mailboxes(&acc.id, &keep)?;
    if fresh {
        app.mail.place_account(&acc.id)?;
    }
    // The inbox first: new mail shows up before the rest catches up.
    out.sort_by_key(|f| f.remote != "INBOX");
    Ok(out)
}

async fn select(s: &mut Imap, remote: &str, condstore: bool) -> async_imap::error::Result<async_imap::types::Mailbox> {
    if condstore { s.select_condstore(remote).await } else { s.select(remote).await }
}

fn seen_of(mb: &async_imap::types::Mailbox) -> Seen {
    Seen { exists: mb.exists, uid_next: mb.uid_next, modseq: mb.highest_modseq }
}

/// Brings one folder in line with the provider; returns how many new
/// messages, and the folder as seen (when synced).
async fn sync_folder(app: &Arc<App>, acc: &Account, s: &mut Imap, f: &Folder, condstore: bool, looked: &mut Looked) -> Result<(usize, Option<Seen>)> {
    // As seen at the session's last pass; not synced now, it is looked at from
    // the start next time.
    let mut before = looked.seen.remove(&f.remote);
    let mb = match select(s, &f.remote, condstore).await {
        Ok(mb) => mb,
        // Deleted since it was listed: the next round forgets it.
        Err(async_imap::error::Error::No(_)) => return Ok((0, None)),
        Err(e) => return Err(e.into()),
    };
    let (known, mut last) = app.mail.remote_state(f.mailbox);
    // (A connection closed there gives a folder without a number.)
    ensure!(mb.uid_validity.is_some() || known.is_none_or(|v| v == 0), "the provider didn't say which folder {} is", f.remote);
    let validity = mb.uid_validity.unwrap_or(0);
    if known.is_some_and(|v| v != validity) {
        app.mail.reset_mailbox(f.mailbox)?;
        looked.forget(&f.remote);
        last = 0;
        before = None;
    }
    // A first fetch brings old mail: nothing to tell of. (A folder empty
    // until now has `last` 0 too, but what comes into it is new.)
    let first = known != Some(validity);
    // A folder's first sync: its recent mail, to show soon; older mail
    // follows (`older`). Not a folder empty until now: what's put in it may
    // be old mail.
    let window = last == 0 && app.mail.filled_since(f.mailbox).is_none();
    let mut new_uids: Vec<u32> = if window {
        let since = (now() - FIRST_DAYS * 86400).max(acc.mail_from().unwrap_or(0));
        search(s, &format!("SINCE {}", util::imap_date(since))).await?.into_iter().collect()
    } else if mb.uid_next.is_some_and(|n| n <= last + 1) {
        Vec::new()
    } else {
        search(s, &format!("UID {}:*", last + 1)).await?.into_iter().filter(|u| *u > last).collect()
    };
    new_uids.sort_unstable();
    let mut added = 0;
    for chunk in new_uids.chunks(25) {
        let mut arrived = Vec::new();
        let (all, whole) = bodies(s, chunk, "UID FLAGS INTERNALDATE BODY.PEEK[]").await?;
        // Nothing at all: they stay to be fetched, as new mail.
        if all.is_empty() {
            break;
        }
        // `older` asks for the others again.
        if !whole {
            looked.whole.remove(&f.remote);
        }
        for m in &all {
            let (uid, flags, body) = (m.uid, &m.flags, m.body.as_deref().unwrap_or_default());
            let date = m.date.unwrap_or_else(now);
            let kept = slim(acc, body, date);
            let (id, new) = app.mail.add_fetched(f.mailbox, &kept, flags, date, uid)?;
            if new {
                added += 1;
                if f.remote == "INBOX" {
                    invites::from_mail(app, acc, body);
                    if !first && !by_rule(app, acc, f.mailbox, id, body).await && !flags.iter().any(|f| f.eq_ignore_ascii_case("\\Seen")) {
                        arrived.push(id);
                    }
                }
            }
            last = last.max(uid);
        }
        app.mail.set_remote_state(f.mailbox, validity, last)?;
        notify::arrived(app, &arrived);
    }
    // Whatever is older is for `older`, as far as the folder goes now.
    if window {
        last = last.max(mb.uid_next.unwrap_or(1).saturating_sub(1));
    }
    if new_uids.is_empty() || window {
        app.mail.set_remote_state(f.mailbox, validity, last)?;
    }

    // Flags and deletions on the provider's side. With CONDSTORE, when no
    // message left (as many now as before, plus the new ones), only the
    // flags changed since are fetched, if any.
    let rows = app.mail.remote_rows(f.mailbox);
    let now = seen_of(&mb);
    let since = before.filter(|b| condstore && b.modseq.is_some() && now.exists as usize == b.exists as usize + new_uids.len()).and_then(|b| b.modseq);
    if since.is_some() && since == now.modseq {
        return Ok((added, Some(now)));
    }
    if let (Some(since), Some(min)) = (since, rows.iter().map(|r| r.1).min()) {
        let changed = flags_of(s, &format!("{min}:*"), Some(since)).await?;
        let waiting = app.mail.flags_waiting(&acc.id, &f.remote);
        let ids: HashMap<u32, (i64, &Vec<String>)> = rows.iter().map(|(id, uid, flags)| (*uid, (*id, flags))).collect();
        for (uid, a) in changed {
            let (Some((id, flags)), Some(mut a)) = (ids.get(&uid).filter(|_| !waiting.contains(&uid)), a) else { continue };
            let mut b = (*flags).clone();
            a.sort();
            b.sort();
            if a != b {
                app.mail.sync_flags(*id, &a)?;
            }
        }
    } else if let Some(min) = rows.iter().map(|r| r.1).min() {
        let remote = flags_of(s, &format!("{min}:*"), None).await?;
        // `*` is its last message at least.
        ensure!(!remote.is_empty() || mb.exists == 0, "the provider listed none of the {} messages of {}", mb.exists, f.remote);
        let waiting = app.mail.flags_waiting(&acc.id, &f.remote);
        for (id, uid, flags) in rows {
            match remote.get(&uid) {
                None => app.mail.remove(id)?,
                // Changed here since, and the provider not told yet.
                Some(_) if waiting.contains(&uid) => {}
                Some(None) => {}
                Some(Some(r)) => {
                    let mut a = r.clone();
                    let mut b = flags.clone();
                    a.sort();
                    b.sort();
                    if a != b {
                        app.mail.sync_flags(id, r)?;
                    }
                }
            }
        }
    }
    Ok((added, Some(now)))
}

/// Files a message just come into the inbox as a rule says (making the folder
/// in its account if needed); whether it left the inbox. If it can't, it stays.
async fn by_rule(app: &Arc<App>, acc: &Account, inbox: i64, id: i64, raw: &[u8]) -> bool {
    let Some(node) = app.mail.rule_for(raw) else { return false };
    let filed = async {
        if crate::folders::member_in(app, node, &acc.id).await? == inbox {
            return Ok(false);
        }
        app.mail.copy(&[id], node, true)?;
        anyhow::Ok(true)
    };
    filed.await.unwrap_or_else(|e| {
        tracing::warn!(account = %acc.id, node, "a mail rule couldn't file a message: {e:#}");
        false
    })
}

/// How far back a folder's first sync goes; the rest comes after.
const FIRST_DAYS: i64 = 30;
/// Older mail fetched per folder and pass, so new mail isn't kept waiting.
const OLDER_PER_PASS: usize = 500;
/// Older mail fetched per account and day (Gmail allows about 2.5 GB a
/// day through IMAP, and stops the account's IMAP for the day past it).
const OLDER_PER_DAY: u64 = 1_500_000_000;

/// Per account: (day, bytes of older mail fetched that day).
static SPENT: std::sync::LazyLock<std::sync::Mutex<HashMap<String, (i64, u64)>>> = std::sync::LazyLock::new(Default::default);

fn spent(acc: &Account, more: u64) -> u64 {
    let mut s = SPENT.lock().unwrap();
    let today = now() / 86400;
    let e = s.entry(acc.id.clone()).or_insert((today, 0));
    if e.0 != today {
        *e = (today, 0);
    }
    e.1 += more;
    e.1
}

/// The message as kept: without its attachments if it is from before the
/// account keeps them.
fn slim<'a>(acc: &Account, raw: &'a [u8], date: i64) -> std::borrow::Cow<'a, [u8]> {
    match acc.attachments_from().filter(|&t| date < t).and_then(|_| crate::mime::strip(raw)) {
        Some(s) => std::borrow::Cow::Owned(s),
        None => std::borrow::Cow::Borrowed(raw),
    }
}

/// What `older` did in a folder.
#[derive(Default)]
struct Older {
    fetched: usize,
    /// Left for another pass.
    more: bool,
    /// Stopped for the day.
    paused: bool,
}

/// In the folder just synced (still selected): the attachments asked back
/// (kept without them, but now from after the account keeps them), then
/// the older mail since the account keeps it, newest first, a batch per
/// pass. Done once the folder has it all; checked again once per session,
/// for what is missing here all the same (left out by a provider in trouble,
/// or taken for gone).
async fn older(app: &Arc<App>, acc: &Account, s: &mut Imap, f: &Folder, looked: &mut Looked) -> Result<Older> {
    let mut out = Older::default();
    let since = acc.mail_from().unwrap_or(0);
    let budget_left = || spent(acc, 0) < OLDER_PER_DAY;
    let restore = match acc.attachments_from() {
        Some(t) => app.mail.stripped_rows(f.mailbox, t.max(since)),
        None => app.mail.stripped_rows(f.mailbox, since),
    };
    let filled = app.mail.filled_since(f.mailbox).is_some_and(|d| d <= since);
    if !looked.check(&f.remote) {
        return Ok(out);
    }
    if !budget_left() {
        out.paused = true;
        return Ok(out);
    }
    let mut complete = true;
    let rows: HashMap<u32, i64> = restore.iter().map(|(id, uid)| (*uid, *id)).collect();
    for chunk in restore.chunks(25) {
        if !budget_left() || out.fetched >= OLDER_PER_PASS {
            out.more = budget_left();
            out.paused = !budget_left();
            return Ok(out);
        }
        let set: Vec<u32> = chunk.iter().map(|r| r.1).collect();
        let (all, whole) = bodies(s, &set, "UID BODY.PEEK[]").await?;
        complete &= whole;
        for m in &all {
            let (Some(&id), Some(body)) = (rows.get(&m.uid), &m.body) else { continue };
            spent(acc, body.len() as u64);
            app.mail.set_content(id, body)?;
            out.fetched += 1;
        }
    }
    if !restore.is_empty() {
        app.mail.gc_blobs();
    }
    let (_, last) = app.mail.remote_state(f.mailbox);
    let query = if since > 0 { format!("SINCE {}", util::imap_date(since)) } else { "ALL".into() };
    let mut known: HashSet<u32> = app.mail.remote_rows(f.mailbox).into_iter().map(|r| r.1).collect();
    known.extend(app.mail.leaving(&acc.id, &f.remote));
    let mut missing: Vec<u32> = search(s, &query).await?.into_iter().filter(|u| *u <= last && !known.contains(u)).collect();
    if filled && !missing.is_empty() {
        tracing::info!(account = %acc.id, folder = mutf7::decode(&f.remote), "{} messages missing here, fetched again", missing.len());
    }
    missing.sort_unstable_by(|a, b| b.cmp(a));
    for chunk in missing.chunks(25) {
        if !budget_left() || out.fetched >= OLDER_PER_PASS {
            out.more = budget_left();
            out.paused = !budget_left();
            return Ok(out);
        }
        let (all, whole) = bodies(s, chunk, "UID FLAGS INTERNALDATE BODY.PEEK[]").await?;
        complete &= whole;
        // It gives nothing now: the rest later.
        if all.is_empty() {
            break;
        }
        for m in &all {
            let body = m.body.as_deref().unwrap_or_default();
            spent(acc, body.len() as u64);
            let date = m.date.unwrap_or_else(now);
            let (_, new) = app.mail.add_fetched(f.mailbox, &slim(acc, body, date), &m.flags, date, m.uid)?;
            // Invitations in it too, for events still to come.
            if new && f.remote == "INBOX" {
                invites::from_mail(app, acc, body);
            }
            out.fetched += 1;
        }
    }
    if !complete {
        looked.again(&f.remote);
        return Ok(out);
    }
    looked.whole.insert(f.remote.clone(), None);
    if !filled {
        app.mail.set_filled_since(f.mailbox, since)?;
    }
    Ok(out)
}

fn is_refusal(e: &Error) -> bool {
    matches!(e, Error::No(_) | Error::Bad(_))
}

/// Replays ops on the provider, in order. One it refuses, or that the
/// connection breaks on, waits (see `mailstore::ops`), and the others go; a
/// broken connection ends the session.
async fn replay(app: &App, acc: &Account, s: &mut Imap, has_move: bool, has_uidplus: bool, looked: &mut Looked) -> Result<()> {
    // The messages with a change that waits: later ones to them wait too.
    let mut held = HashSet::new();
    for (id, about) in app.mail.due_ops(&acc.id) {
        if about.as_ref().is_some_and(|a| held.contains(a)) {
            continue;
        }
        let Some(op) = app.mail.begin_op(&acc.id, id) else { continue };
        let Err(e) = run_op(app, acc, s, &op, has_move, has_uidplus).await else {
            app.mail.op_done(id);
            continue;
        };
        let given_up = app.mail.op_failed(&acc.id, id, &e.to_string())?;
        tracing::warn!(account = %acc.id, ?op, given_up, "not done by the provider: {e}");
        if given_up && let Some((remote, _)) = op.source() {
            looked.forget(remote);
        }
        held.extend(about);
        if !is_refusal(&e) {
            return Err(e.into());
        }
    }
    Ok(())
}

/// Opens the folder an op's message is in, if it still numbers its messages
/// as when valet last looked.
async fn open(app: &App, acc: &Account, s: &mut Imap, remote: &str) -> Answer<()> {
    let mb = s.select(remote).await?;
    let known = app.mail.remote_validity(&acc.id, remote);
    match mb.uid_validity {
        None if known.is_some_and(|v| v != 0) => Err(Error::ConnectionLost),
        v if known.is_some_and(|k| k != v.unwrap_or(0)) => Err(Error::No("the folder numbers its messages anew".into())),
        _ => Ok(()),
    }
}

async fn append(s: &mut Imap, to: &str, flags: &[String], raw: &[u8]) -> Answer<()> {
    let id = s.run_command(format!("APPEND {} {} {{{}}}", quoted(to), flag_list(flags), raw.len())).await?;
    // Refused before the message is sent, or told to go on.
    loop {
        let Some(r) = s.read_response().await? else { return Err(Error::ConnectionLost) };
        match r.parsed() {
            Response::Continue(_) => break,
            Response::Done { tag, status, outcome } if *tag == id => {
                let create = if matches!(outcome.code, Some(ResponseCode::TryCreate)) { TRY_CREATE } else { "" };
                let said = format!("{create}{}", outcome.information.as_deref().unwrap_or("no reason given"));
                return Err(if *status == Status::Bad { Error::Bad(said) } else { Error::No(said) });
            }
            _ => {}
        }
    }
    s.get_mut().write_all(raw).await?;
    s.run_command_untagged("").await?;
    answers(s, &id, |_| {}).await
}

async fn run_op(app: &App, acc: &Account, s: &mut Imap, op: &Op, has_move: bool, has_uidplus: bool) -> Answer<()> {
    let nothing = |_: &Response<'_>| {};
    match op {
        Op::Flags { remote, uid, add, remove, .. } => {
            open(app, acc, s, remote).await?;
            if !add.is_empty() {
                ask(s, &format!("UID STORE {uid} +FLAGS.SILENT {}", flag_list(add)), nothing).await?;
            }
            if !remove.is_empty() {
                ask(s, &format!("UID STORE {uid} -FLAGS.SILENT {}", flag_list(remove)), nothing).await?;
            }
        }
        Op::Expunge { remote, uid } => {
            open(app, acc, s, remote).await?;
            expunge(s, *uid, has_uidplus).await?;
        }
        Op::Move { remote, uid, to, .. } => {
            open(app, acc, s, remote).await?;
            if has_move {
                ask(s, &format!("UID MOVE {uid} {}", quoted(to)), nothing).await?;
            } else {
                ask(s, &format!("UID COPY {uid} {}", quoted(to)), nothing).await?;
                expunge(s, *uid, false).await?;
            }
        }
        Op::Copy { remote, uid, to, .. } => {
            open(app, acc, s, remote).await?;
            ask(s, &format!("UID COPY {uid} {}", quoted(to)), nothing).await?;
        }
        Op::Append { to, blob, flags, .. } => {
            let Some(raw) = app.mail.blob(blob) else { return Ok(()) };
            match append(s, to, flags, &raw).await {
                // Its folder went meanwhile: made again, for the message not to be lost.
                Err(Error::No(e)) if e.starts_with(TRY_CREATE) => {
                    ask(s, &format!("CREATE {}", quoted(to)), nothing).await?;
                    append(s, to, flags, &raw).await?;
                }
                r => r?,
            }
        }
    }
    Ok(())
}

async fn expunge(s: &mut Imap, uid: u32, has_uidplus: bool) -> Answer<()> {
    ask(s, &format!("UID STORE {uid} +FLAGS.SILENT (\\Deleted)"), |_| {}).await?;
    let all = if has_uidplus { format!("UID EXPUNGE {uid}") } else { "EXPUNGE".into() };
    ask(s, &all, |_| {}).await
}

#[cfg(test)]
mod tests;
