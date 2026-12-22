//! The changes waiting for a provider (see [`Op`]): which can go now, what
//! happens to those it refuses, and changes to a message still on its way
//! (moved or saved here, its copy at the provider not seen yet).
//!
//! A refused change is tried again after longer and longer waits, over about
//! a day; the others go meanwhile, but for those to the same message, which
//! keep their order. Then the message goes back where the provider has it,
//! and the Mail page says so. A message saved here (APPEND), which the
//! provider doesn't have, is never given up: it keeps trying.

use std::collections::HashSet;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::{MailStore, Msg, Op, now};

/// Seconds before a refused change is tried again: after its first refusal,
/// its second… Refused once more than that, it is given up.
const WAITS: [i64; 6] = [60, 5 * 60, 30 * 60, 2 * 3600, 6 * 3600, 12 * 3600];

/// How long mail an app saves in Sent waits, when the provider puts what is
/// sent through it there by itself: once its copy is seen, ours needn't go.
pub(super) const SENT_WAIT: i64 = 30 * 60;

/// A change the provider kept refusing, given up.
#[derive(Clone, Debug, PartialEq)]
pub struct Refused {
    /// `Moving “Invoice” from INBOX to Work`.
    pub what: String,
    pub error: String,
    pub at: i64,
}

impl Op {
    /// The provider's folder and UID of the message it changes, if it's there
    /// (UID 0: not known yet).
    pub fn source(&self) -> Option<(&str, u32)> {
        match self {
            Op::Flags { remote, uid, .. } | Op::Expunge { remote, uid } | Op::Move { remote, uid, .. } | Op::Copy { remote, uid, .. } => Some((remote, *uid)),
            Op::Append { .. } => None,
        }
    }

    /// Where it puts a message: the provider's folder, and the UID here of
    /// the row waiting for it there.
    fn target(&self) -> Option<(&str, Option<u32>)> {
        match self {
            Op::Move { to, placed, .. } | Op::Copy { to, placed, .. } | Op::Append { to, placed, .. } => Some((to, *placed)),
            _ => None,
        }
    }

    fn aim(&mut self, folder: String, uid: u32) {
        if let Op::Move { to, placed, .. } | Op::Copy { to, placed, .. } | Op::Append { to, placed, .. } = self {
            *to = folder;
            *placed = Some(uid);
        }
    }

    /// The folders it names, to follow a rename.
    fn folders(&mut self) -> Vec<&mut String> {
        match self {
            Op::Flags { remote, .. } | Op::Expunge { remote, .. } => vec![remote],
            Op::Move { remote, to, .. } | Op::Copy { remote, to, .. } => vec![remote, to],
            Op::Append { to, .. } => vec![to],
        }
    }
}

struct Waiting {
    id: i64,
    account: String,
    op: Op,
    due: i64,
}

/// The waiting changes, in order: an account's, or everyone's.
fn waiting(c: &Connection, account: Option<&str>) -> rusqlite::Result<Vec<Waiting>> {
    let mut st = c.prepare_cached("SELECT id, account, op, COALESCE(due, 0) FROM ops WHERE ?1 IS NULL OR account = ?1 ORDER BY id")?;
    let rows = st.query_map([account], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?, r.get(3)?)))?;
    Ok(rows.filter_map(Result::ok).filter_map(|(id, account, s, due)| Some(Waiting { id, account, op: serde_json::from_str(&s).ok()?, due })).collect())
}

fn save(c: &Connection, id: i64, op: &Op) -> Result<()> {
    c.execute("UPDATE ops SET op = ?2 WHERE id = ?1", params![id, serde_json::to_string(op)?])?;
    Ok(())
}

fn folder(c: &Connection, account: &str, remote: &str) -> rusqlite::Result<Option<i64>> {
    c.query_row("SELECT id FROM mailboxes WHERE account = ?1 AND remote = ?2", [account, remote], |r| r.get(0)).optional()
}

/// The row with this UID (here) in the provider's folder `remote`: its id, and its
/// UID at the provider, once known.
fn placed_row(c: &Connection, account: &str, remote: &str, uid: u32) -> rusqlite::Result<Option<(i64, Option<u32>)>> {
    c.query_row(
        "SELECT m.id, m.remote_uid FROM messages m JOIN mailboxes b ON b.id = m.mailbox WHERE b.account = ?1 AND b.remote = ?2 AND m.uid = ?3",
        params![account, remote, uid],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
}

fn drop_row(c: &Connection, id: i64) -> rusqlite::Result<usize> {
    c.execute("DELETE FROM messages WHERE id = ?1 OR link = ?1", [id])
}

/// What a waiting change does, for the Mail page.
fn describe(c: &Connection, account: &str, op: &Op) -> String {
    let blob: Option<String> = match op {
        Op::Append { blob, .. } => Some(blob.clone()),
        _ => op
            .target()
            .and_then(|(to, uid)| placed_row(c, account, to, uid?).ok()?)
            .or_else(|| {
                let (remote, uid) = op.source()?;
                c.query_row(
                    "SELECT m.id, m.remote_uid FROM messages m JOIN mailboxes b ON b.id = m.mailbox WHERE b.account = ?1 AND b.remote = ?2 AND m.remote_uid = ?3",
                    params![account, remote, uid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .ok()?
            })
            .and_then(|(id, _)| c.query_row("SELECT blob FROM messages WHERE id = ?1", [id], |r| r.get(0)).ok()),
    };
    let subject = blob
        .and_then(|b| c.query_row("SELECT data FROM blobs WHERE hash = ?1", [b], |r| r.get(0)).ok())
        .and_then(|data| mail_parser::MessageParser::default().parse_headers(&super::unpack(data)).and_then(|m| m.subject().map(str::to_string)))
        .map_or("a message".to_string(), |s| format!("“{s}”"));
    let name = crate::mutf7::decode;
    match op {
        Op::Flags { remote, add, remove, .. } => {
            let flags: Vec<String> = add.iter().map(|f| format!("+{f}")).chain(remove.iter().map(|f| format!("-{f}"))).collect();
            format!("Marking {subject} in {} ({})", name(remote), flags.join(" "))
        }
        Op::Expunge { remote, .. } => format!("Deleting {subject} from {}", name(remote)),
        Op::Move { remote, to, .. } => format!("Moving {subject} from {} to {}", name(remote), name(to)),
        Op::Copy { remote, to, .. } => format!("Copying {subject} from {} to {}", name(remote), name(to)),
        Op::Append { to, .. } => format!("Saving {subject} in {}", name(to)),
    }
}

/// Whether the account's changes stay here (it no longer syncs).
fn is_retired(c: &Connection, account: &str) -> rusqlite::Result<bool> {
    let data = c.query_row("SELECT data FROM accounts WHERE id = ?1", [account], |r| r.get::<_, String>(0)).optional()?;
    Ok(data.and_then(|d| serde_json::from_str::<crate::accounts::Account>(&d).ok()).is_some_and(|a| a.retired.is_some()))
}

impl MailStore {
    /// Queues a change for the provider, not before `due` (Unix seconds); a
    /// retired account's changes stay here. The caller wakes the sync.
    pub(super) fn queue(c: &Connection, account: &str, op: &Op, due: Option<i64>) -> Result<()> {
        if !is_retired(c, account)? {
            c.execute("INSERT INTO ops (account, op, due) VALUES (?1, ?2, ?3)", params![account, serde_json::to_string(op)?, due])?;
        }
        Ok(())
    }

    /// The changes that can go now, in order, each with the message it is
    /// about: not those waiting to be tried again, nor later ones to the same
    /// message, nor flags of a message the provider hasn't shown yet.
    pub fn due_ops(&self, account: &str) -> Vec<(i64, Option<(String, u32)>)> {
        let c = self.db();
        let now = now();
        let mut held = HashSet::new();
        let mut out = Vec::new();
        for w in waiting(&c, Some(account)).unwrap_or_default() {
            let about = match &w.op {
                Op::Flags { remote, uid: 0, placed: Some(p), .. } => match placed_row(&c, account, remote, *p) {
                    Ok(Some((_, None))) => continue,
                    Ok(Some((_, Some(uid)))) => Some((remote.clone(), uid)),
                    // Gone since: `begin_op` drops it.
                    _ => None,
                },
                op => op.source().map(|(r, u)| (r.to_string(), u)),
            };
            if w.due > now || about.as_ref().is_some_and(|a| held.contains(a)) {
                held.extend(about);
                continue;
            }
            out.push((w.id, about));
        }
        out
    }

    /// As if the refused changes had waited long enough.
    #[cfg(test)]
    pub fn waited(&self) {
        self.db().execute("UPDATE ops SET due = NULL", []).unwrap();
    }

    /// Seconds until the next change that waits can be tried again.
    pub fn next_due(&self, account: &str) -> Option<u64> {
        let now = now();
        let due: Option<i64> = self.db().query_row("SELECT MIN(due) FROM ops WHERE account = ?1 AND due > ?2", params![account, now], |r| r.get(0)).ok().flatten();
        due.map(|d| (d - now) as u64)
    }

    /// The change about to go, as it is now (it may have been called off, or
    /// aimed elsewhere, since it was listed). None when there's nothing to
    /// do: called off, or a message already where it was to be put.
    pub fn begin_op(&self, account: &str, id: i64) -> Option<Op> {
        let op = {
            let c = self.db();
            let s: String = c.query_row("SELECT op FROM ops WHERE id = ?1 AND account = ?2", params![id, account], |r| r.get(0)).optional().ok()??;
            let mut op: Op = serde_json::from_str(&s).ok()?;
            let there = match &mut op {
                Op::Flags { remote, uid, placed: Some(p), .. } if *uid == 0 => match placed_row(&c, account, remote, *p).ok()? {
                    Some((_, known)) => {
                        *uid = known?;
                        false
                    }
                    None => true,
                },
                Op::Copy { to, placed: Some(p), .. } | Op::Append { to, placed: Some(p), .. } => {
                    placed_row(&c, account, to, *p).ok()?.is_some_and(|(_, known)| known.is_some())
                }
                _ => false,
            };
            if !there {
                self.running.lock().unwrap().insert(account.to_string(), id);
                return Some(op);
            }
            op
        };
        tracing::debug!(account, ?op, "nothing left to do");
        self.op_done(id);
        None
    }

    /// The provider did it. A message put in another account then leaves the
    /// one it was in.
    pub fn op_done(&self, id: i64) {
        let done = || -> Result<Option<String>> {
            let c = self.db();
            let tx = c.unchecked_transaction()?;
            let op: Option<String> = tx.query_row("SELECT op FROM ops WHERE id = ?1", [id], |r| r.get(0)).optional()?;
            tx.execute("DELETE FROM ops WHERE id = ?1", [id])?;
            let mut wake = None;
            if let Some(Op::Append { from: Some((account, remote, uid)), .. }) = op.and_then(|s| serde_json::from_str(&s).ok()) {
                Self::queue(&tx, &account, &Op::Expunge { remote, uid }, None)?;
                wake = Some(account);
            }
            tx.commit()?;
            self.running.lock().unwrap().retain(|_, r| *r != id);
            Ok(wake)
        };
        match done() {
            Ok(Some(account)) => self.waker(&account).notify_one(),
            Ok(None) => {}
            Err(e) => tracing::warn!("a change done isn't noted: {e:#}"),
        }
    }

    /// The provider refused it, or the connection broke on it: it waits, or
    /// is given up. True if given up.
    pub fn op_failed(&self, account: &str, id: i64, error: &str) -> Result<bool> {
        let given_up = {
            let c = self.db();
            let tx = c.unchecked_transaction()?;
            self.running.lock().unwrap().retain(|_, r| *r != id);
            let row: Option<(String, i64)> = tx.query_row("SELECT op, tries FROM ops WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            let Some((s, tries)) = row else { return Ok(false) };
            let op: Op = serde_json::from_str(&s)?;
            // Deleted here while it was being saved there: it needn't be.
            if let Op::Append { to, placed: Some(p), .. } = &op
                && let Some(b) = folder(&tx, account, to)?
                && tx.execute("DELETE FROM doomed WHERE mailbox = ?1 AND uid = ?2 AND onward IS NULL", params![b, p])? > 0
            {
                tx.execute("DELETE FROM ops WHERE id = ?1", [id])?;
                tx.commit()?;
                return Ok(false);
            }
            let what = describe(&tx, account, &op);
            let wait = match (WAITS.get(tries as usize), &op) {
                (Some(w), _) => Some(*w),
                (None, Op::Append { .. }) => WAITS.last().copied(),
                _ => None,
            };
            match wait {
                Some(w) => {
                    tx.execute("UPDATE ops SET tries = tries + 1, due = ?2, error = ?3 WHERE id = ?1", params![id, now() + w, format!("{what}: {error}")])?;
                }
                None => {
                    tx.execute("DELETE FROM ops WHERE id = ?1", [id])?;
                    if put_back(&tx, account, &op)? {
                        tx.execute("DELETE FROM refused WHERE at < ?1", [now() - 30 * 86400])?;
                        tx.execute("INSERT INTO refused (account, what, error, at) VALUES (?1, ?2, ?3, ?4)", params![account, what, error, now()])?;
                    }
                }
            }
            tx.commit()?;
            wait.is_none()
        };
        if given_up {
            self.notify();
        }
        Ok(given_up)
    }

    /// The changes given up lately, the latest first.
    pub fn refused(&self, account: &str) -> Vec<Refused> {
        let c = self.db();
        let mut st = c.prepare("SELECT what, error, at FROM refused WHERE account = ?1 AND at > ?2 ORDER BY id DESC LIMIT 10").unwrap();
        st.query_map(params![account, now() - 7 * 86400], |r| Ok(Refused { what: r.get(0)?, error: r.get(1)?, at: r.get(2)? })).unwrap().filter_map(Result::ok).collect()
    }

    /// The messages (UIDs at the provider) of its folder `remote` whose flags,
    /// changed here, still wait to reach it: what it says of them is older.
    pub fn flags_waiting(&self, account: &str, remote: &str) -> HashSet<u32> {
        let c = self.db();
        waiting(&c, Some(account))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|w| match w.op {
                Op::Flags { remote: r, uid: 0, placed: Some(p), .. } if r == remote => placed_row(&c, account, remote, p).ok()??.1,
                Op::Flags { remote: r, uid, .. } if r == remote => Some(uid),
                _ => None,
            })
            .collect()
    }

    /// The messages (UIDs at the provider) moved or deleted here that its
    /// folder `remote` still has: not missing here.
    pub fn leaving(&self, account: &str, remote: &str) -> HashSet<u32> {
        waiting(&self.db(), None)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|w| match w.op {
                Op::Expunge { remote: r, uid } | Op::Move { remote: r, uid, .. } if w.account == account && r == remote => Some(uid),
                Op::Append { from: Some((a, r, uid)), .. } if a == account && r == remote => Some(uid),
                _ => None,
            })
            .collect()
    }

    /// The waiting change that puts `m`, a message still on its way, where it
    /// is; None once the provider was asked.
    fn on_its_way(&self, c: &Connection, account: &str, remote: &str, m: &Msg) -> Result<Option<(i64, Op)>> {
        let running = self.running.lock().unwrap().get(account).copied();
        Ok(waiting(c, Some(account))?
            .into_iter()
            .filter(|w| Some(w.id) != running)
            .find(|w| match w.op.target() {
                Some((to, Some(uid))) => to == remote && uid == m.uid,
                // Queued by an older valet.
                Some((to, None)) => to == remote && matches!(&w.op, Op::Append { blob, .. } if *blob == m.blob),
                None => false,
            })
            .map(|w| (w.id, w.op)))
    }

    /// `m`, still on its way to the folder `remote`, was moved on: its row is
    /// now `row` (UID `uid`) in the folder `to`.
    pub(super) fn send_on(&self, c: &Connection, account: &str, remote: &str, m: &Msg, (row, to_folder, uid, to): (i64, i64, u32, &str)) -> Result<()> {
        if is_retired(c, account)? {
            return Ok(());
        }
        // The flags changed on the way go with it.
        for w in waiting(c, Some(account))? {
            if let Op::Flags { remote: r, uid: 0, placed: Some(p), add, remove } = w.op
                && r == remote
                && p == m.uid
            {
                save(c, w.id, &Op::Flags { remote: to.to_string(), uid: 0, placed: Some(uid), add, remove })?;
            }
        }
        match self.on_its_way(c, account, remote, m)? {
            // Back where it was, before it left.
            Some((id, Op::Move { remote: home, uid: there, .. })) if home == to => {
                c.execute("DELETE FROM ops WHERE id = ?1", [id])?;
                c.execute("UPDATE messages SET remote_uid = ?2 WHERE id = ?1", params![row, there])?;
            }
            Some((id, mut op)) => {
                op.aim(to.to_string(), uid);
                save(c, id, &op)?;
                c.execute("UPDATE ops SET tries = 0, due = NULL WHERE id = ?1", [id])?;
            }
            // The provider has it, or is getting it: moved on once seen there.
            None => {
                let n = c.execute("UPDATE doomed SET onward = ?3, onward_uid = ?4 WHERE onward = ?1 AND onward_uid = ?2", params![m.mailbox, m.uid, to_folder, uid])?;
                if n == 0 {
                    doom(c, m, Some((to_folder, uid)))?;
                }
            }
        }
        Ok(())
    }

    /// `m`, still on its way to the folder `remote`, was deleted.
    pub(super) fn call_off(&self, c: &Connection, account: &str, remote: &str, m: &Msg) -> Result<()> {
        if is_retired(c, account)? {
            return Ok(());
        }
        for w in waiting(c, Some(account))? {
            if matches!(&w.op, Op::Flags { remote: r, uid: 0, placed: Some(p), .. } if r == remote && *p == m.uid) {
                c.execute("DELETE FROM ops WHERE id = ?1", [w.id])?;
            }
        }
        match self.on_its_way(c, account, remote, m)? {
            // Deleted where the provider has it.
            Some((id, Op::Move { remote, uid, .. })) => {
                save(c, id, &Op::Expunge { remote, uid })?;
                c.execute("UPDATE ops SET tries = 0, due = NULL WHERE id = ?1", [id])?;
            }
            Some((id, op)) => {
                c.execute("DELETE FROM ops WHERE id = ?1", [id])?;
                if let Op::Append { from: Some((account, remote, uid)), .. } = op {
                    Self::queue(c, &account, &Op::Expunge { remote, uid }, None)?;
                }
            }
            None => {
                let n = c.execute("UPDATE doomed SET onward = NULL, onward_uid = NULL WHERE onward = ?1 AND onward_uid = ?2", params![m.mailbox, m.uid])?;
                if n == 0 {
                    doom(c, m, None)?;
                }
            }
        }
        Ok(())
    }

    /// A folder at the provider is no more (`gone`), or numbers its messages
    /// anew: what waits for its messages by their old numbers goes. A message
    /// moved out of a folder now gone is saved where it was moved to, from
    /// the copy here.
    pub(super) fn forget_ops_from(c: &Connection, account: &str, remote: &str, gone: bool) -> Result<()> {
        for w in waiting(c, None)? {
            match w.op {
                Op::Append { to, blob, flags, placed, from: Some((a, r, _)) } if a == account && r == remote => {
                    save(c, w.id, &Op::Append { to, blob, flags, placed, from: None })?;
                }
                Op::Move { remote: r, to, placed, .. } if w.account == account && r == remote => {
                    let row = placed.and_then(|p| placed_row(c, account, &to, p).ok()?).filter(|(_, known)| known.is_none());
                    let kept: Option<(String, String)> = row
                        .and_then(|(id, _)| c.query_row("SELECT m.blob, m.flags FROM messages m LEFT JOIN facts x ON x.hash = m.blob WHERE m.id = ?1 AND COALESCE(x.removed, 0) = 0", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok()?);
                    match kept {
                        Some((blob, flags)) if gone => save(c, w.id, &Op::Append { to, blob, flags: super::split_flags(&flags), placed, from: None })?,
                        _ => {
                            c.execute("DELETE FROM ops WHERE id = ?1", [w.id])?;
                            // Numbered anew, the folder is fetched again, with this message.
                            if let Some((id, _)) = row.filter(|_| !gone) {
                                drop_row(c, id)?;
                            }
                        }
                    }
                }
                op if w.account == account && op.source().is_some_and(|(r, _)| r == remote) => {
                    c.execute("DELETE FROM ops WHERE id = ?1", [w.id])?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The waiting changes follow a folder renamed at the provider.
    pub(super) fn rename_ops(c: &Connection, account: &str, renamed: impl Fn(&str) -> Option<String>) -> Result<()> {
        for mut w in waiting(c, None)? {
            let mut changed = false;
            if w.account == account {
                for f in w.op.folders() {
                    if let Some(n) = renamed(f) {
                        *f = n;
                        changed = true;
                    }
                }
            }
            if let Op::Append { from: Some((a, r, _)), .. } = &mut w.op
                && a == account
                && let Some(n) = renamed(r)
            {
                *r = n;
                changed = true;
            }
            if changed {
                save(c, w.id, &w.op)?;
            }
        }
        Ok(())
    }
}

/// Once the provider shows `m` (a row that goes) in its folder, it is
/// deleted there, or moved on to the row `onward` (folder, UID here).
fn doom(c: &Connection, m: &Msg, onward: Option<(i64, u32)>) -> Result<()> {
    let mid: String = c.query_row("SELECT message_id FROM messages WHERE id = ?1", [m.id], |r| r.get(0))?;
    c.execute(
        "INSERT INTO doomed (mailbox, blob, message_id, uid, onward, onward_uid, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![m.mailbox, m.blob, mid, m.uid, onward.map(|o| o.0), onward.map(|o| o.1), now()],
    )?;
    Ok(())
}

/// A change given up: what it did here is undone, as far as it isn't already
/// (flags, and a message deleted, come back with the folder's next look).
/// False if the provider had done it after all.
fn put_back(c: &Connection, account: &str, op: &Op) -> Result<bool> {
    let (Op::Move { remote, uid, to, placed: Some(placed) } | Op::Copy { remote, uid, to, placed: Some(placed) }) = op else { return Ok(true) };
    let mut row = placed_row(c, account, to, *placed)?;
    if row.is_none()
        && let Some(b) = folder(c, account, to)?
    {
        // Moved on or deleted while the provider was asked.
        let onward: Option<(Option<i64>, Option<u32>)> =
            c.query_row("SELECT onward, onward_uid FROM doomed WHERE mailbox = ?1 AND uid = ?2", params![b, placed], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        c.execute("DELETE FROM doomed WHERE mailbox = ?1 AND uid = ?2", params![b, placed])?;
        if let Some((Some(b), Some(u))) = onward {
            row = c.query_row("SELECT id, remote_uid FROM messages WHERE mailbox = ?1 AND uid = ?2", params![b, u], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        }
    }
    let Some((row, known)) = row else { return Ok(true) };
    if known.is_some() {
        return Ok(false);
    }
    let Some(home) = folder(c, account, remote)? else { return Ok(true) };
    let there: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM messages WHERE mailbox = ?1 AND remote_uid = ?2)", params![home, uid], |r| r.get(0))?;
    if !there {
        let (blob, flags, date, size, mid): (String, String, i64, i64, String) =
            c.query_row("SELECT blob, flags, date, size, message_id FROM messages WHERE id = ?1", [row], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        MailStore::insert_row(c, home, &blob, &flags, date, size as usize, &mid, Some(*uid), None)?;
        for w in waiting(c, Some(account))? {
            match w.op {
                // Copied, then deleted there (a move, as some apps do it): the
                // deletion would take the only copy.
                Op::Expunge { remote: r, uid: u } if r == *remote && u == *uid => {
                    c.execute("DELETE FROM ops WHERE id = ?1", [w.id])?;
                }
                // Its flags changed meanwhile are for the message there.
                Op::Flags { remote: r, uid: 0, placed: Some(p), add, remove } if r == *to && p == *placed => {
                    save(c, w.id, &Op::Flags { remote: remote.clone(), uid: *uid, placed: None, add, remove })?;
                }
                _ => {}
            }
        }
    }
    drop_row(c, row)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::super::{MailStore, message_id};
    use super::*;

    fn raw(id: &str) -> Vec<u8> {
        format!("Message-ID: <{id}>\r\nSubject: {id}\r\n\r\nbody\r\n").into_bytes()
    }

    fn store() -> MailStore {
        let s = MailStore::memory();
        for id in ["a", "b", "old"] {
            let retired = if id == "old" { r#","retired":1"# } else { "" };
            let json = format!(r#"{{"id":"{id}","name":"{id}","address":"{id}@x.fr","imap":"i:993","smtp":"s:465","password":"p"{retired}}}"#);
            s.put_account(&serde_json::from_str(&json).unwrap()).unwrap();
        }
        s
    }

    #[test]
    fn mail_moves_to_another_account_whole_or_not_at_all() {
        let s = store();
        let a = s.remote_mailbox("a", "INBOX", "Accounts/a/Inbox", "").unwrap();
        let (b, old) = (s.remote_mailbox("b", "Keep", "Accounts/b/Keep", "").unwrap(), s.remote_mailbox("old", "Keep", "Accounts/old/Keep", "").unwrap());
        let more = s.remote_mailbox("a", "More", "Accounts/a/More", "").unwrap();
        let full = b"Message-ID: <f>\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nhi\r\n--b\r\nContent-Type: application/pdf; name=f.pdf\r\nContent-Disposition: attachment; filename=f.pdf\r\n\r\nPDF\r\n--b--\r\n";
        let (whole, _) = s.add_fetched(a, &raw("whole"), &[], 0, 4).unwrap();
        let (slim, _) = s.add_fetched(a, &crate::mime::strip(full).unwrap(), &[], 0, 5).unwrap();
        assert!(s.copy(&[whole, slim], b, true).is_err() && s.copy(&[slim], b, false).is_err());
        assert!(s.messages(a).len() == 2 && s.messages(b).is_empty() && s.ops("a").is_empty() && s.ops("b").is_empty(), "none of them went");
        assert!(s.copy(&[whole], old, true).is_err(), "it would stay in valet only");
        s.copy(&[slim], more, true).unwrap();
        assert!(matches!(&s.ops("a")[0].1, Op::Move { uid: 5, .. }), "in its own account, the provider moves it whole");

        // Deleted from the first once the second has it, not before.
        s.copy(&[whole], b, true).unwrap();
        assert_eq!((s.ops("a").len(), s.leaving("a", "INBOX")), (1, [4, 5].into()));
        let (id, _) = s.ops("b")[0];
        s.begin_op("b", id).unwrap();
        assert!(!s.op_failed("b", id, "full").unwrap() && s.ops("a").len() == 1);
        assert!(s.copy(&[s.messages(b)[0].id], a, true).is_err(), "still on its way");
        s.op_done(id);
        assert_eq!(s.ops("a").last().unwrap().1, Op::Expunge { remote: "INBOX".into(), uid: 4 });
    }

    #[test]
    fn a_draft_saved_again_leaves_nothing_even_if_the_provider_rewrites_it() {
        let s = store();
        let d = s.remote_mailbox("a", "Drafts", "Accounts/a/Drafts", "\\Drafts").unwrap();
        let v1 = s.append_row(d, &raw("v1"), &[], 0).unwrap();
        let (op, _) = s.ops("a")[0];
        s.begin_op("a", op).unwrap();
        // Saved again while the first is being saved there.
        s.append_row(d, &raw("v2"), &[], 0).unwrap();
        s.expunge(&[v1]).unwrap();
        s.op_done(op);
        let rewritten = [b"X-Exchange: 1\r\n".to_vec(), raw("v1")].concat();
        s.add_fetched(d, &rewritten, &[], 0, 1).unwrap();
        assert_eq!(s.count(d).0, 1);
        assert!(matches!(s.ops("a").last().unwrap().1, Op::Expunge { uid: 1, .. }));
        s.add_fetched(d, &[b"X-Exchange: 1\r\n".to_vec(), raw("v2")].concat(), &[], 0, 2).unwrap();
        assert_eq!((s.count(d).0, s.messages(d)[0].remote_uid), (1, Some(2)));

        // Refused after all, the one deleted meanwhile isn't tried again.
        let v3 = s.append_row(d, &raw("v3"), &[], 0).unwrap();
        let (op, _) = *s.ops("a").last().unwrap();
        s.begin_op("a", op).unwrap();
        s.expunge(&[v3]).unwrap();
        assert!(!s.op_failed("a", op, "busy").unwrap());
        assert!(!s.ops("a").iter().any(|(id, _)| *id == op));
        s.add_fetched(d, &raw("v3"), &[], 0, 3).unwrap();
        assert_eq!(s.count(d).0, 2, "nor is one put there later taken for it");

        // Never seen there: one that comes long after isn't deleted.
        let v4 = s.append_row(d, &raw("v4"), &[], 0).unwrap();
        s.op_done(s.ops("a").last().unwrap().0);
        s.expunge(&[v4]).unwrap();
        s.db().execute("UPDATE doomed SET at = at - 8 * 86400", []).unwrap();
        s.add_fetched(d, &raw("v4"), &[], 0, 4).unwrap();
        assert_eq!(s.count(d).0, 3);
    }

    #[test]
    fn drafts_sharing_a_message_id_are_told_apart() {
        let s = store();
        let d = s.remote_mailbox("a", "Drafts", "Accounts/a/Drafts", "\\Drafts").unwrap();
        let v = |body: &str| [raw("same"), body.as_bytes().to_vec()].concat();
        let v1 = s.append_row(d, &v("one"), &[], 0).unwrap();
        s.begin_op("a", s.ops("a")[0].0).unwrap();
        s.append_row(d, &v("two"), &[], 0).unwrap();
        s.expunge(&[v1]).unwrap();
        s.add_fetched(d, &v("two"), &[], 0, 2).unwrap();
        assert_eq!(s.messages(d)[0].remote_uid, Some(2), "the one kept, whichever comes first");
        s.add_fetched(d, &v("one"), &[], 0, 1).unwrap();
        assert_eq!(s.count(d).0, 1);
        assert_eq!(message_id(&v("one")), message_id(&v("two")));
    }

    #[test]
    fn waiting_changes_follow_a_renamed_folder() {
        let s = store();
        let a = s.remote_mailbox("a", "Work", "Accounts/a/Work", "").unwrap();
        let sub = s.remote_mailbox("a", "Work/Sub", "Accounts/a/Work/Sub", "").unwrap();
        let (id, _) = s.add_fetched(a, &raw("m"), &[], 0, 3).unwrap();
        s.copy(&[id], sub, true).unwrap();
        s.rename_mailboxes("a", "Work", "Job", "/", "Accounts/a/Work", "Accounts/a/Job").unwrap();
        assert!(matches!(&s.ops("a")[0].1, Op::Move { remote, to, .. } if remote == "Job" && to == "Job/Sub"));
    }

    #[test]
    fn a_database_of_before_keeps_its_waiting_changes() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            r#"CREATE TABLE ops (id INTEGER PRIMARY KEY, account TEXT NOT NULL, op TEXT NOT NULL, tries INTEGER NOT NULL DEFAULT 0, error TEXT);
            CREATE TABLE doomed (mailbox INTEGER NOT NULL, blob TEXT NOT NULL);
            INSERT INTO doomed VALUES (2, 'h');
            INSERT INTO ops (account, op, tries) VALUES ('a', '{"op":"flags","remote":"INBOX","uid":7,"add":["\\Seen"],"remove":[]}', 0),
                ('a', '{"op":"move","remote":"INBOX","uid":7,"to":"Work"}', 4), ('a', '{"op":"append","to":"Sent","blob":"h","flags":[]}', 0);"#,
        )
        .unwrap();
        let s = MailStore::with(c).unwrap();
        assert_eq!(s.due_ops("a").len(), 3);
        assert!(matches!(s.begin_op("a", 2), Some(Op::Move { uid: 7, placed: None, .. })));
        assert!(!s.op_failed("a", 2, "busy").unwrap(), "waits like the others now");
        assert_eq!(s.due_ops("a").iter().map(|o| o.0).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(s.db().query_row("SELECT COUNT(*) FROM doomed WHERE message_id = '' AND onward IS NULL", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    }
}
