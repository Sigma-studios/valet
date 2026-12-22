//! The sync against a small IMAP server that can be told to refuse, hang up
//! or fall silent.

use std::sync::Mutex;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

use super::*;
use crate::accounts::{Io, Watched};
use crate::mailstore::{MailStore, StoreMode, message_id};

const DAY: i64 = 86400;

#[derive(Clone)]
struct Mail {
    uid: u32,
    flags: Vec<String>,
    raw: Vec<u8>,
    date: i64,
    modseq: u64,
}

struct Remote {
    name: String,
    validity: u32,
    next: u32,
    mail: Vec<Mail>,
}

#[derive(Clone, Copy, Debug)]
enum Fault {
    /// The command is refused.
    No,
    /// What it asks for comes but for the last message, then the refusal.
    Part,
    /// `* BYE`, and the connection closes.
    Bye,
    /// The connection closes, the command unanswered.
    Close,
}

#[derive(Default)]
struct Server {
    folders: Vec<Remote>,
    /// The next `n` commands with this text in them (as `[folder] command`) fail so.
    faults: Vec<(String, Fault, usize)>,
    /// What happens as the next command with this text has been answered,
    /// before valet gets the answer.
    then: Vec<(String, Then)>,
    /// It has CONDSTORE; and its count of changes.
    condstore: bool,
    modseq: u64,
    /// A message it can't give.
    broken: Option<u32>,
    log: Vec<String>,
}

type Then = Box<dyn FnOnce(&mut Server) + Send>;
type Srv = Arc<Mutex<Server>>;

impl Server {
    fn folder(&mut self, name: &str) -> Option<&mut Remote> {
        self.folders.iter_mut().find(|f| f.name == name)
    }

    fn add(&mut self, name: &str) {
        self.folders.push(Remote { name: name.into(), validity: 7, next: 1, mail: Vec::new() });
    }

    fn put(&mut self, folder: &str, raw: Vec<u8>, date: i64) -> u32 {
        self.modseq += 1;
        let modseq = self.modseq;
        let f = self.folder(folder).unwrap();
        f.next += 1;
        f.mail.push(Mail { uid: f.next - 1, flags: vec![], raw, date, modseq });
        f.next - 1
    }

    fn answer(&mut self, sel: &mut String, cmd: &str, body: Option<Vec<u8>>) -> (Vec<u8>, String) {
        let words: Vec<&str> = cmd.split(' ').collect();
        let name = |w: &str| w.trim_matches('"').to_string();
        let mut out = Vec::new();
        let mut done = "OK done";
        match words[0] {
            "CAPABILITY" => out.extend(format!("* CAPABILITY IMAP4rev1 IDLE MOVE UIDPLUS{}\r\n", if self.condstore { " CONDSTORE" } else { "" }).bytes()),
            "LIST" => self.folders.iter().for_each(|f| out.extend(format!("* LIST () \"/\" \"{}\"\r\n", f.name).bytes())),
            "CREATE" => self.add(&name(words[1])),
            "SELECT" => match self.folder(&name(words[1])) {
                Some(f) => {
                    out.extend(format!("* {} EXISTS\r\n* OK [UIDVALIDITY {}] v\r\n* OK [UIDNEXT {}] n\r\n", f.mail.len(), f.validity, f.next).bytes());
                    if cmd.ends_with("(CONDSTORE)") {
                        out.extend(format!("* OK [HIGHESTMODSEQ {}] m\r\n", f.mail.iter().map(|m| m.modseq).max().unwrap_or(1)).bytes());
                    }
                    *sel = name(words[1]);
                }
                None => done = "NO no such folder",
            },
            "APPEND" => match self.folder(&name(words[1])) {
                Some(_) => {
                    self.put(&name(words[1]), body.unwrap(), now());
                }
                None => done = "NO [TRYCREATE] no such folder",
            },
            "UID" => {
                self.modseq += 1;
                let (broken, modseq) = (self.broken, self.modseq);
                let f = self.folder(sel).unwrap();
                let within = |set: &str, u: u32| {
                    set.split(',').any(|i| match i.split_once(':') {
                        Some((a, "*")) => u >= a.parse().unwrap(),
                        Some((a, b)) => (a.parse().unwrap()..=b.parse().unwrap()).contains(&u),
                        None => i.parse() == Ok(u),
                    })
                };
                match words[1] {
                    "SEARCH" => {
                        let hit = f.mail.iter().filter(|m| match words[2] {
                            "SINCE" => m.date.div_euclid(DAY) >= util::parse_imap_date(words[3]).unwrap(),
                            "UID" => within(words[3], m.uid),
                            _ => true,
                        });
                        out.extend(format!("* SEARCH {}\r\n", hit.map(|m| m.uid.to_string()).collect::<Vec<_>>().join(" ")).bytes());
                    }
                    "FETCH" => {
                        let since = cmd.split_once("(CHANGEDSINCE ").map(|(_, n)| n.trim_end_matches(')').parse().unwrap());
                        for (i, m) in f.mail.iter().enumerate().filter(|(_, m)| within(words[2], m.uid) && since.is_none_or(|n| m.modseq > n)) {
                            if cmd.contains("BODY") && broken == Some(m.uid) {
                                done = "NO Some messages could not be FETCHed (Failure)";
                                continue;
                            }
                            out.extend(format!("* {} FETCH (UID {} FLAGS ({})", i + 1, m.uid, m.flags.join(" ")).bytes());
                            if since.is_some() {
                                out.extend(format!(" MODSEQ ({})", m.modseq).bytes());
                            }
                            if cmd.contains("BODY") {
                                out.extend(format!(" INTERNALDATE \"{}\" BODY[] {{{}}}\r\n", util::imap_datetime(m.date), m.raw.len()).bytes());
                                out.extend(&m.raw);
                            }
                            out.extend(b")\r\n");
                        }
                    }
                    "STORE" => {
                        let flags: Vec<String> = cmd.rsplit_once('(').unwrap().1.trim_end_matches(')').split(' ').map(String::from).collect();
                        for m in f.mail.iter_mut().filter(|m| within(words[2], m.uid)) {
                            m.flags.retain(|x| !flags.contains(x));
                            m.modseq = modseq;
                            if words[3].starts_with('+') {
                                m.flags.extend(flags.clone());
                            }
                        }
                    }
                    "EXPUNGE" => f.mail.retain(|m| !within(words[2], m.uid)),
                    "MOVE" | "COPY" => {
                        let some: Vec<Mail> = f.mail.iter().filter(|m| within(words[2], m.uid)).cloned().collect();
                        if words[1] == "MOVE" {
                            f.mail.retain(|m| !within(words[2], m.uid));
                        }
                        for m in some {
                            let uid = self.put(&name(words[3]), m.raw, m.date);
                            self.folder(&name(words[3])).unwrap().mail.iter_mut().find(|n| n.uid == uid).unwrap().flags = m.flags;
                        }
                    }
                    _ => done = "BAD what?",
                }
            }
            _ => {}
        }
        (out, done.to_string())
    }
}

async fn serve(srv: Srv, l: TcpListener) {
    loop {
        let (stream, _) = l.accept().await.unwrap();
        let srv = srv.clone();
        tokio::spawn(async move {
            let (r, mut w) = stream.into_split();
            let mut r = BufReader::new(r);
            let mut sel = String::new();
            w.write_all(b"* OK hello\r\n").await?;
            loop {
                let mut line = String::new();
                if r.read_line(&mut line).await? == 0 {
                    return Ok(());
                }
                let (tag, cmd) = line.trim_end().split_once(' ').unwrap_or_default();
                let fault = {
                    let mut s = srv.lock().unwrap();
                    let said = format!("[{sel}] {cmd}");
                    s.log.push(said.clone());
                    s.faults.iter_mut().find(|(text, _, n)| *n > 0 && said.contains(text.as_str())).map(|f| {
                        f.2 -= 1;
                        f.1
                    })
                };
                match fault {
                    Some(Fault::No) => {
                        w.write_all(format!("{tag} NO [UNAVAILABLE] Server busy\r\n").as_bytes()).await?;
                        continue;
                    }
                    Some(Fault::Bye) => {
                        w.write_all(b"* BYE Connection is closed. 13\r\n").await?;
                        return Ok(());
                    }
                    Some(Fault::Close) => return Ok(()),
                    _ => {}
                }
                if cmd == "IDLE" {
                    w.write_all(b"+ idling\r\n").await?;
                    r.read_line(&mut String::new()).await?;
                    w.write_all(format!("{tag} OK done\r\n").as_bytes()).await?;
                    continue;
                }
                let mut body = None;
                if cmd.starts_with("APPEND") {
                    w.write_all(b"* OK a moment\r\n+ go on\r\n").await?;
                    let n: usize = cmd.rsplit_once('{').unwrap().1.trim_end_matches('}').parse().unwrap();
                    let mut b = vec![0; n + 2];
                    r.read_exact(&mut b).await?;
                    b.truncate(n);
                    body = Some(b);
                }
                let (mut out, mut done) = {
                    let mut s = srv.lock().unwrap();
                    let answer = s.answer(&mut sel, cmd, body);
                    if let Some(i) = s.then.iter().position(|(text, _)| cmd.contains(text.as_str())) {
                        s.then.remove(i).1(&mut s);
                    }
                    answer
                };
                if let Some(Fault::Part) = fault {
                    let last = out.windows(2).rposition(|w| w == b"* ").unwrap_or(0);
                    out.truncate(last);
                    done = "NO Server busy".into();
                }
                out.extend(format!("{tag} {done}\r\n").bytes());
                w.write_all(&out).await?;
            }
            #[allow(unreachable_code)]
            std::io::Result::Ok(())
        });
    }
}

fn raw(id: &str) -> Vec<u8> {
    format!("From: a@far.test\r\nMessage-ID: <{id}>\r\nSubject: {id}\r\n\r\nbody\r\n").into_bytes()
}

struct Bench {
    app: Arc<App>,
    srv: Srv,
}

impl Bench {
    /// An account `w` at a server with these folders, not synced yet.
    async fn new(folders: &[&str], more: &str) -> Bench {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = Srv::default();
        folders.iter().for_each(|f| srv.lock().unwrap().add(f));
        tokio::spawn(serve(srv.clone(), l));
        let mail = MailStore::memory();
        let json = format!(r#"{{"id":"w","name":"W","address":"me@b.c","imap":"127.0.0.1:{port}","smtp":"127.0.0.1:1","password":"p","tls":false{more}}}"#);
        mail.put_account(&serde_json::from_str(&json).unwrap()).unwrap();
        let config = crate::Config { user: "me".into(), password: "a long test password".into(), addresses: vec![] };
        Bench { app: Arc::new(App::new(crate::store::Store::memory(), config, mail)), srv }
    }

    /// The same, synced, with these messages.
    async fn with(folders: &[&str], mail: &[(&str, &str, i64)]) -> Bench {
        let b = Bench::new(folders, "").await;
        mail.iter().for_each(|(f, id, age)| b.put(f, id, *age));
        b.session().await;
        b
    }

    fn put(&self, folder: &str, id: &str, age: i64) {
        self.srv.lock().unwrap().put(folder, raw(id), now() - age * DAY);
    }

    fn fault(&self, text: &str, fault: Fault, times: usize) {
        self.srv.lock().unwrap().faults.push((text.into(), fault, times));
    }

    fn then(&self, text: &str, what: impl FnOnce(&mut Server) + Send + 'static) {
        self.srv.lock().unwrap().then.push((text.into(), Box::new(what)));
    }

    /// A new session, through its first passes.
    async fn session(&self) {
        let n = self.app.mail.passes("w").started;
        restart(&self.app, "w");
        self.settled(n).await;
    }

    /// Wakes the sync, and waits until it is back in IDLE.
    async fn pass(&self) {
        let n = self.app.mail.passes("w").started;
        self.app.mail.waker("w").notify_one();
        self.settled(n).await;
    }

    async fn settled(&self, after: u64) {
        let mut waits = 0;
        for _ in 0..7500 {
            tokio::time::sleep(Duration::from_millis(4)).await;
            let p = self.app.mail.passes("w");
            let idle = self.srv.lock().unwrap().log.last().is_some_and(|l| l.ends_with("] IDLE"));
            if idle && p.finished > after && p.finished == p.started {
                waits += 1;
                if waits == 5 {
                    return;
                }
            } else {
                waits = 0;
                // Not kept waiting by a session's error.
                if p.failed > 0 {
                    self.app.mail.waker("w").notify_one();
                }
            }
        }
        panic!("the sync never settled: {:?}", self.app.mail.status("w"));
    }

    fn folder(&self, remote: &str) -> i64 {
        self.app.mail.mailboxes().into_iter().find(|m| m.remote.as_deref() == Some(remote)).unwrap().id
    }

    fn rows(&self, remote: &str) -> Vec<crate::mailstore::Msg> {
        self.app.mail.messages(self.folder(remote))
    }

    /// The Message-IDs in a folder: here, and at the provider.
    fn both(&self, remote: &str) -> (Vec<String>, Vec<String>) {
        let id = |raw: &[u8]| message_id(raw).trim_matches(['<', '>']).to_string();
        let mut here: Vec<String> = self.rows(remote).iter().map(|m| id(&self.app.mail.blob(&m.blob).unwrap())).collect();
        let mut there: Vec<String> = self.srv.lock().unwrap().folder(remote).unwrap().mail.iter().map(|m| id(&m.raw)).collect();
        here.sort();
        there.sort();
        (here, there)
    }

    #[track_caller]
    fn holds(&self, remote: &str, ids: &[&str]) {
        let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
        assert_eq!(self.both(remote), (ids.clone(), ids), "{remote}: here, and at the provider");
    }

    fn asked(&self, text: &str) -> usize {
        self.srv.lock().unwrap().log.iter().filter(|l| l.contains(text)).count()
    }

    fn mv(&self, from: &str, id: &str, to: &str) {
        let row = self.row(from, id);
        self.app.mail.copy(&[row], self.folder(to), true).unwrap();
    }

    fn row(&self, remote: &str, id: &str) -> i64 {
        self.rows(remote).into_iter().find(|m| message_id(&self.app.mail.blob(&m.blob).unwrap()) == format!("<{id}>")).unwrap().id
    }
}

// What a provider refuses, or leaves out, isn't gone.

#[tokio::test]
async fn a_folder_keeps_its_mail_when_its_flags_are_refused_or_cut() {
    for fault in [Fault::No, Fault::Part, Fault::Bye, Fault::Close] {
        let b = Bench::with(&["INBOX", "Work"], &[("Work", "a", 1), ("Work", "b", 90), ("Work", "c", 90)]).await;
        let rows: Vec<i64> = b.rows("Work").iter().map(|m| m.id).collect();
        b.fault("[Work] UID FETCH 1:* (UID FLAGS)", fault, 1);
        b.pass().await;
        assert_eq!(b.rows("Work").iter().map(|m| m.id).collect::<Vec<_>>(), rows, "{fault:?}");
        // What did go still goes.
        b.srv.lock().unwrap().folder("Work").unwrap().mail.remove(0);
        b.pass().await;
        b.holds("Work", &["b", "c"]);
    }
}

#[tokio::test]
async fn flags_changed_there_come_when_only_changes_are_asked_for() {
    let b = Bench::new(&["INBOX", "Work"], "").await;
    b.srv.lock().unwrap().condstore = true;
    ["a", "b"].iter().for_each(|id| b.put("Work", id, 0));
    b.session().await;
    let flag = |i: usize, flag: &str| {
        let mut s = b.srv.lock().unwrap();
        s.modseq += 1;
        let modseq = s.modseq;
        let m = &mut s.folder("Work").unwrap().mail[i];
        m.flags.push(flag.into());
        m.modseq = modseq;
    };
    let flags = || b.rows("Work").into_iter().map(|m| m.flags).collect::<Vec<_>>();
    flag(0, "\\Seen");
    b.srv.lock().unwrap().log.clear();
    b.pass().await;
    assert_eq!(flags(), [vec!["\\Seen".to_string()], vec![]]);
    assert_eq!((b.asked("CHANGEDSINCE"), b.asked("(UID FLAGS)")), (1, 1), "only the changes");
    for fault in [Fault::No, Fault::Part, Fault::Close] {
        b.fault("CHANGEDSINCE", fault, 1);
        flag(1, &format!("{fault:?}"));
        b.pass().await;
        b.pass().await;
        assert!(flags()[1].contains(&format!("{fault:?}")), "a refusal doesn't lose the change");
    }
    b.holds("Work", &["a", "b"]);
}

#[tokio::test]
async fn a_refused_folder_doesnt_hold_back_the_others_and_is_said() {
    let b = Bench::with(&["INBOX", "Work", "Zoo"], &[]).await;
    b.put("Work", "w", 0);
    b.put("Zoo", "z", 0);
    b.fault("[Work] UID SEARCH", Fault::No, 1);
    b.pass().await;
    b.holds("Zoo", &["z"]);
    let (ok, said, _) = b.app.mail.status("w").unwrap();
    assert!(ok && said.contains("2 folders in sync") && said.contains("Work (") && said.contains("Server busy"), "{said}");
    b.pass().await;
    b.holds("Work", &["w"]);
}

#[tokio::test]
async fn the_tree_stays_when_the_list_of_folders_is_refused_or_cut() {
    for fault in [Fault::No, Fault::Part, Fault::Bye, Fault::Close] {
        let b = Bench::with(&["Work", "INBOX"], &[("Work", "w", 0)]).await;
        let mine = b.app.mail.create_node(None, "Mine").unwrap();
        b.app.mail.set_members(mine, &[b.folder("Work")]).unwrap();
        let work = b.folder("Work");
        b.fault("LIST", fault, 1);
        b.pass().await;
        assert_eq!(b.app.mail.node(mine).unwrap().members, [work], "{fault:?}");
        assert_eq!(b.app.mail.count(mine).0, 1);
    }
}

#[tokio::test]
async fn a_folder_made_here_while_the_list_comes_stays_in_the_tree() {
    let b = Bench::with(&["INBOX"], &[("INBOX", "a", 0)]).await;
    let (app, row) = (b.app.clone(), b.row("INBOX", "a"));
    b.then("LIST", move |s| {
        s.add("New");
        let new = app.mail.remote_mailbox("w", "New", "Accounts/W/New", "").unwrap();
        let mine = app.mail.create_node(None, "Mine").unwrap();
        app.mail.set_members(mine, &[new]).unwrap();
        app.mail.copy(&[row], mine, true).unwrap();
    });
    b.pass().await;
    b.holds("New", &["a"]);
    let mine = b.app.mail.mailboxes().into_iter().find(|m| m.name == "Mine").unwrap().id;
    assert_eq!((b.app.mail.count(mine).0, b.app.mail.node(mine).unwrap().members), (1, vec![b.folder("New")]));
}

#[tokio::test]
async fn a_select_left_unanswered_is_no_new_folder() {
    let b = Bench::with(&["INBOX", "Work"], &[("Work", "w", 0)]).await;
    let row = b.rows("Work")[0].id;
    b.fault("SELECT \"Work\"", Fault::Close, 1);
    b.pass().await;
    assert_eq!(b.rows("Work")[0].id, row);
}

#[tokio::test]
async fn older_mail_refused_is_fetched_later() {
    let b = Bench::new(&["INBOX", "Work"], "").await;
    (0..60).for_each(|i| b.put("Work", &format!("m{i:02}"), 90));
    b.fault("[Work] UID FETCH 35,", Fault::No, 1);
    b.fault("[Work] UID FETCH 3", Fault::No, 3);
    b.session().await;
    assert!(b.rows("Work").len() < 60 && b.app.mail.filled_since(b.folder("Work")).is_none(), "not called complete");
    b.session().await;
    assert_eq!(b.rows("Work").len(), 60);
    assert_eq!(b.app.mail.filled_since(b.folder("Work")), Some(0));
}

#[tokio::test]
async fn a_message_the_provider_cant_give_doesnt_hide_the_others_nor_is_forgotten() {
    let b = Bench::with(&["INBOX"], &[("INBOX", "old", 1)]).await;
    b.srv.lock().unwrap().broken = Some(2);
    ["bad", "good", "last"].iter().for_each(|id| b.put("INBOX", id, 0));
    b.pass().await;
    assert_eq!(b.both("INBOX").0, ["good", "last", "old"]);
    let asked = b.asked("UID SEARCH ALL");
    b.pass().await;
    assert_eq!(b.asked("UID SEARCH ALL"), asked, "not at every pass");
    b.srv.lock().unwrap().broken = None;
    b.session().await;
    b.holds("INBOX", &["bad", "good", "last", "old"]);

    // Alone, and new: it comes as new mail once the provider gives it.
    b.srv.lock().unwrap().broken = Some(5);
    b.put("INBOX", "alone", 0);
    b.pass().await;
    let badge = b.app.mail.badge();
    b.srv.lock().unwrap().broken = None;
    b.pass().await;
    assert_eq!(b.app.mail.badge(), badge + 1);
}

#[tokio::test(start_paused = true)]
async fn a_message_not_given_is_asked_for_less_and_less_often() {
    let mut l = Looked::default();
    assert!(l.check("Work"));
    for minutes in [1, 2, 4, 8, 16, 32, 64, 128, 256, 360, 360] {
        l.again("Work");
        tokio::time::advance(Duration::from_secs(minutes * 60 - 1)).await;
        assert!(!l.check("Work"), "{minutes}");
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(l.check("Work"), "{minutes}");
    }
}

#[tokio::test]
async fn mail_lost_here_comes_back_once_per_session_without_the_rest() {
    let b = Bench::new(&["INBOX", "Work"], r#","mail_since":"2020-01-01","attachments_since":"2022-01-01""#).await;
    let file = |id: &str| {
        format!("Message-ID: <{id}>\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nhi\r\n--b\r\nContent-Type: application/pdf; name=f.pdf\r\nContent-Disposition: attachment; filename=f.pdf\r\nContent-Transfer-Encoding: base64\r\n\r\nAAAABBBBCCCC\r\n--b--\r\n").into_bytes()
    };
    for id in ["2019-05-05", "2021-05-05", "2023-05-05", "2024-05-05"] {
        b.srv.lock().unwrap().put("Work", file(id), accounts::day_start(id).unwrap());
    }
    b.session().await;
    assert_eq!(b.both("Work").0, ["2021-05-05", "2023-05-05", "2024-05-05"], "since the day it is kept");
    // As a refusal used to do.
    for id in ["2021-05-05", "2023-05-05"] {
        b.app.mail.remove(b.row("Work", id)).unwrap();
    }
    b.srv.lock().unwrap().log.clear();
    b.pass().await;
    assert_eq!((b.asked("BODY"), b.asked("[Work] UID SEARCH SINCE")), (0, 0), "once per session");
    b.session().await;
    b.pass().await;
    assert_eq!(b.both("Work").0, ["2021-05-05", "2023-05-05", "2024-05-05"], "still not the one from before");
    assert_eq!((b.asked("BODY"), b.asked("[Work] UID FETCH 3,2 (UID FLAGS INTERNALDATE"), b.asked("[Work] UID SEARCH SINCE")), (1, 1, 1), "those only");
    let kept = |id: &str| String::from_utf8(b.app.mail.blob(&b.app.mail.message(b.row("Work", id)).unwrap().blob).unwrap()).unwrap();
    assert!(!kept("2021-05-05").contains("AAAABBBB") && kept("2023-05-05").contains("AAAABBBB"), "the older without its attachment");
    assert_eq!(b.app.mail.badge(), 0, "nothing told as new");
}

#[tokio::test]
async fn a_refused_deletion_is_done_later_and_not_undone_meanwhile() {
    let b = Bench::with(&["INBOX", "Work"], &[("Work", "a", 0), ("Work", "b", 0)]).await;
    b.fault("UID EXPUNGE", Fault::No, 1);
    b.app.mail.expunge(&[b.row("Work", "a")]).unwrap();
    b.pass().await;
    b.session().await;
    assert_eq!(b.both("Work"), (vec!["b".into()], vec!["a".into(), "b".into()]), "not fetched back while it waits");
    assert_eq!(b.app.mail.pending_ops("w").0, 1);
    b.app.mail.waited();
    b.pass().await;
    b.holds("Work", &["b"]);

    // Given up, the message is here as it is there.
    b.fault("UID EXPUNGE", Fault::No, 7);
    b.app.mail.expunge(&[b.row("Work", "b")]).unwrap();
    for _ in 0..7 {
        b.app.mail.waited();
        b.pass().await;
    }
    b.holds("Work", &["b"]);
    let refused = b.app.mail.refused("w");
    assert!(refused.len() == 1 && refused[0].what.starts_with("Deleting") && refused[0].error.contains("Server busy"), "{refused:?}");
}

// A refused APPEND.

#[tokio::test]
async fn a_refused_save_waits_and_nothing_else_does() {
    for fault in [Fault::No, Fault::Bye] {
        let b = Bench::with(&["INBOX", "Sent"], &[("INBOX", "a", 0)]).await;
        b.fault("APPEND", fault, 8);
        b.app.mail.append(b.folder("Sent"), &raw("sent"), &["\\Seen".into()], now()).unwrap();
        b.app.mail.expunge(&[b.row("INBOX", "a")]).unwrap();
        b.put("INBOX", "new", 0);
        b.pass().await;
        b.holds("INBOX", &["new"]);
        let (n, why) = b.app.mail.pending_ops("w");
        assert!(n == 1 && why.as_ref().is_some_and(|w| w.starts_with("Saving “sent” in Sent: ")), "{why:?}");
        for _ in 0..7 {
            b.app.mail.waited();
            b.pass().await;
        }
        assert_eq!(b.both("Sent"), (vec!["sent".into()], vec![]), "never given up: the provider hasn't got it");
        b.app.mail.waited();
        b.pass().await;
        b.holds("Sent", &["sent"]);
        assert!(b.rows("Sent")[0].remote_uid.is_some() && b.app.mail.pending_ops("w").0 == 0);
    }
}

#[tokio::test]
async fn a_message_saved_in_a_folder_gone_makes_it_again() {
    let b = Bench::with(&["INBOX", "Sent"], &[]).await;
    b.srv.lock().unwrap().folders.retain(|f| f.name != "Sent");
    b.app.mail.append(b.folder("Sent"), &raw("sent"), &[], now()).unwrap();
    b.pass().await;
    b.holds("Sent", &["sent"]);
}

// Old mail in a new folder.

#[tokio::test]
async fn old_mail_put_in_a_folder_empty_until_now_shows() {
    let b = Bench::with(&["INBOX", "Tax", "Bills"], &[("INBOX", "bill", 300)]).await;
    b.put("Tax", "receipt", 300);
    b.mv("INBOX", "bill", "Bills");
    b.pass().await;
    b.holds("Tax", &["receipt"]);
    b.holds("Bills", &["bill"]);
    b.app.mail.expunge(&[b.row("Bills", "bill")]).unwrap();
    b.pass().await;
    b.holds("Bills", &[]);
}

#[tokio::test]
async fn old_mail_missed_in_such_a_folder_before_is_found() {
    let b = Bench::with(&["INBOX", "Tax"], &[]).await;
    b.put("Tax", "receipt", 300);
    // As it was left: looked at, the message passed over.
    b.app.mail.set_remote_state(b.folder("Tax"), 7, 1).unwrap();
    b.session().await;
    b.holds("Tax", &["receipt"]);
}

// Waiting on a provider.

#[tokio::test]
async fn new_mail_doesnt_wait_for_idle_to_end_however_it_comes() {
    let b = Bench::with(&["INBOX", "Work"], &[]).await;
    // Each once the inbox had its turn in a pass.
    for id in ["a", "b", "c"] {
        b.then("SELECT \"Work\"", move |s| {
            s.put("INBOX", raw(id), now());
        });
    }
    b.pass().await;
    b.holds("INBOX", &["a", "b", "c"]);
}

/// A session on a server that logs in, then answers as `then` does.
async fn session_with<F: Future<Output = ()> + Send + 'static>(then: impl FnOnce(tokio::io::DuplexStream) -> F) -> Imap {
    let (a, mut b) = tokio::io::duplex(1 << 16);
    b.write_all(b"* OK hello\r\nA0001 OK in\r\n").await.unwrap();
    tokio::spawn(then(b));
    let stream: Box<dyn Io> = Box::new(Watched::new(a, Duration::from_secs(600)));
    let mut c = async_imap::Client::new(stream);
    c.read_response().await.unwrap();
    c.login("u", "p").await.map_err(|e| e.0).unwrap()
}

#[tokio::test(start_paused = true)]
async fn idle_ends_in_time_though_the_provider_says_its_still_here() {
    // As many as when it was opened: no news.
    assert_eq!(idled("* 3 EXISTS\r\n* 0 RECENT\r\n").await, 540);
}

#[tokio::test(start_paused = true)]
async fn mail_come_as_idle_starts_is_news() {
    assert_eq!(idled("* 4 EXISTS\r\n* 1 RECENT\r\n").await, 0);
    assert_eq!(idled("* 2 EXPUNGE\r\n").await, 0);
}

/// How long IDLE takes, on an inbox of 3 messages, with a provider that says
/// `first` before it says it waits, then only that it's still here.
async fn idled(first: &'static str) -> u64 {
    let s = session_with(move |mut b| async move {
        let mut r = [0; 4096];
        while !String::from_utf8_lossy(&r).contains("IDLE") {
            assert!(b.read(&mut r).await.unwrap() > 0);
        }
        b.write_all(format!("{first}+ idling\r\n").as_bytes()).await.unwrap();
        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(120)) => b.write_all(b"* OK Still here\r\n").await.unwrap(),
                n = b.read(&mut r) => {
                    if String::from_utf8_lossy(&r[..n.unwrap()]).contains("DONE") {
                        b.write_all(b"A0002 OK done\r\n").await.unwrap();
                        break;
                    }
                }
            }
        }
        std::future::pending().await
    })
    .await;
    let t = Instant::now();
    idle(s, 3, &Notify::new(), Duration::from_secs(540)).await.unwrap();
    t.elapsed().as_secs()
}

#[tokio::test(start_paused = true)]
async fn a_provider_gone_silent_ends_the_session() {
    let mut s = session_with(|mut b| async move {
        // Slow is fine: a line every five minutes.
        for i in 1..=5 {
            tokio::time::sleep(Duration::from_secs(300)).await;
            b.write_all(format!("* SEARCH {i}\r\n").as_bytes()).await.unwrap();
        }
        let mut r = vec![0; 4096];
        while b.read(&mut r).await.is_ok_and(|n| n > 0) {}
    })
    .await;
    let t = Instant::now();
    let e = search(&mut s, "ALL").await.unwrap_err();
    assert!(e.to_string().contains("stopped answering"), "{e}");
    assert_eq!(t.elapsed().as_secs(), 5 * 300 + 600);
}

// Refused changes.

#[tokio::test]
async fn a_refused_move_waits_apart_then_goes() {
    let b = Bench::with(&["INBOX", "Work"], &[("INBOX", "a", 0), ("INBOX", "b", 0)]).await;
    b.fault("UID MOVE 1", Fault::No, 2);
    b.app.mail.store(&[b.row("INBOX", "a")], &StoreMode::Add, &["\\Flagged".into()]).unwrap();
    b.mv("INBOX", "a", "Work");
    b.mv("INBOX", "b", "Work");
    b.pass().await;
    b.pass().await;
    assert_eq!(b.asked("UID MOVE 1"), 1, "not again at once");
    assert_eq!(b.both("Work"), (vec!["a".into(), "b".into()], vec!["b".into()]));
    assert!(b.app.mail.next_due("w").is_some_and(|s| (50..=60).contains(&s)));
    b.app.mail.waited();
    b.pass().await;
    assert!(b.app.mail.next_due("w").is_some_and(|s| (290..=300).contains(&s)), "longer the second time");
    b.app.mail.waited();
    b.pass().await;
    b.holds("Work", &["a", "b"]);
    b.holds("INBOX", &[]);
    assert_eq!(b.app.mail.message(b.row("Work", "a")).unwrap().flags, ["\\Flagged"]);
}

#[tokio::test]
async fn a_move_given_up_puts_the_message_back_and_says_so() {
    let b = Bench::with(&["INBOX", "Work"], &[("INBOX", "a", 100)]).await;
    b.fault("UID MOVE", Fault::No, 7);
    b.mv("INBOX", "a", "Work");
    let row = b.row("Work", "a");
    b.app.mail.store(&[row], &StoreMode::Add, &["\\Seen".into()]).unwrap();
    for _ in 0..6 {
        b.app.mail.waited();
        b.pass().await;
    }
    assert!(b.app.mail.refused("w").is_empty());
    b.app.mail.waited();
    b.pass().await;
    b.holds("INBOX", &["a"]);
    b.holds("Work", &[]);
    assert_eq!(b.app.mail.count(b.app.mail.all_inboxes()).0, 1, "in the tree's inbox too");
    let refused = b.app.mail.refused("w");
    assert_eq!((refused.len(), refused[0].what.as_str()), (1, "Moving “a” from INBOX to Work"));
    b.pass().await;
    assert_eq!(b.app.mail.message(b.row("INBOX", "a")).unwrap().flags, ["\\Seen"], "read on the way, still");
    assert_eq!(b.srv.lock().unwrap().folder("INBOX").unwrap().mail[0].flags, ["\\Seen"]);
    assert_eq!(b.app.mail.pending_ops("w"), (0, None));
}

#[tokio::test]
async fn copied_then_deleted_the_message_isnt_lost_if_the_copy_is_refused() {
    let b = Bench::with(&["INBOX", "Work"], &[("INBOX", "a", 0)]).await;
    b.fault("UID COPY", Fault::No, 7);
    let row = b.row("INBOX", "a");
    b.app.mail.copy(&[row], b.folder("Work"), false).unwrap();
    b.app.mail.expunge(&[row]).unwrap();
    for _ in 0..7 {
        b.app.mail.waited();
        b.pass().await;
        assert_eq!(b.both("INBOX").1, ["a"], "not deleted before it is copied");
    }
    b.holds("INBOX", &["a"]);
    b.holds("Work", &[]);
}

#[tokio::test]
async fn flags_changed_here_arent_undone_while_they_wait() {
    let b = Bench::with(&["INBOX", "Work"], &[("Work", "a", 0)]).await;
    b.fault("UID STORE", Fault::No, 7);
    b.app.mail.store(&[b.row("Work", "a")], &StoreMode::Add, &["\\Seen".into()]).unwrap();
    b.pass().await;
    b.session().await;
    assert_eq!(b.rows("Work")[0].flags, ["\\Seen"]);
    for _ in 0..6 {
        b.app.mail.waited();
        b.pass().await;
    }
    assert!(b.rows("Work")[0].flags.is_empty(), "given up: as the provider has it");
    assert_eq!(b.app.mail.refused("w")[0].what, "Marking “a” in Work (+\\Seen)");
}

#[tokio::test]
async fn a_waiting_change_never_reaches_another_message() {
    let b = Bench::with(&["INBOX", "Work"], &[("Work", "a", 0), ("Work", "b", 0)]).await;
    b.fault("UID EXPUNGE", Fault::No, 1);
    b.fault("UID MOVE", Fault::No, 1);
    b.app.mail.expunge(&[b.row("Work", "a")]).unwrap();
    b.mv("Work", "b", "INBOX");
    b.pass().await;
    // The provider numbers the folder anew: 1 and 2 are others now.
    {
        let mut s = b.srv.lock().unwrap();
        let f = s.folder("Work").unwrap();
        f.validity = 8;
        f.mail.reverse();
        f.mail.iter_mut().zip(1..).for_each(|(m, uid)| m.uid = uid);
    }
    b.app.mail.waited();
    b.pass().await;
    b.app.mail.waited();
    b.pass().await;
    b.holds("Work", &["a", "b"]);
    b.holds("INBOX", &[]);
}

#[tokio::test]
async fn a_message_moved_out_of_a_folder_then_deleted_is_kept() {
    let b = Bench::with(&["INBOX", "Old", "Work"], &[("Old", "a", 0)]).await;
    b.fault("UID MOVE", Fault::No, 1);
    b.mv("Old", "a", "Work");
    b.pass().await;
    b.srv.lock().unwrap().folders.retain(|f| f.name != "Old");
    b.app.mail.waited();
    b.pass().await;
    b.app.mail.waited();
    b.pass().await;
    b.holds("Work", &["a"]);
}

// Changes to a message on its way.

#[tokio::test]
async fn moved_twice_and_read_before_the_provider_knew() {
    let b = Bench::with(&["INBOX", "B", "C"], &[("INBOX", "m", 0), ("INBOX", "back", 0), ("INBOX", "gone", 0)]).await;
    b.mv("INBOX", "m", "B");
    b.app.mail.store(&[b.row("B", "m")], &StoreMode::Add, &["\\Seen".into()]).unwrap();
    b.mv("B", "m", "C");
    b.app.mail.store(&[b.row("C", "m")], &StoreMode::Add, &["\\Flagged".into()]).unwrap();
    b.mv("INBOX", "back", "B");
    b.mv("B", "back", "INBOX");
    b.mv("INBOX", "gone", "B");
    b.app.mail.expunge(&[b.row("B", "gone")]).unwrap();
    b.pass().await;
    b.holds("INBOX", &["back"]);
    b.holds("B", &[]);
    b.holds("C", &["m"]);
    assert_eq!(b.rows("C")[0].flags, ["\\Flagged", "\\Seen"]);
    let there = b.srv.lock().unwrap().folder("C").unwrap().mail[0].flags.clone();
    assert!(there.contains(&"\\Seen".to_string()) && there.contains(&"\\Flagged".to_string()), "{there:?}");
}

#[tokio::test]
async fn moved_on_once_the_provider_had_it_but_hadnt_shown_it() {
    let b = Bench::with(&["INBOX", "B", "C", "D"], &[("INBOX", "m", 0), ("INBOX", "x", 0)]).await;
    // The folder it goes to isn't looked at for now.
    b.fault("SELECT \"B\"", Fault::No, 1);
    b.mv("INBOX", "m", "B");
    b.mv("INBOX", "x", "B");
    b.pass().await;
    assert_eq!(b.both("B").1, ["m", "x"]);
    b.mv("B", "m", "C");
    b.app.mail.store(&[b.row("C", "m")], &StoreMode::Add, &["\\Seen".into()]).unwrap();
    b.mv("C", "m", "D");
    b.app.mail.expunge(&[b.row("B", "x")]).unwrap();
    b.pass().await;
    b.pass().await;
    b.holds("B", &[]);
    b.holds("C", &[]);
    b.holds("D", &["m"]);
    assert_eq!(b.rows("D")[0].flags, ["\\Seen"]);
    assert_eq!(b.srv.lock().unwrap().folder("D").unwrap().mail[0].flags, ["\\Seen"]);
}

// Sent mail.

#[tokio::test]
async fn an_apps_copy_of_sent_mail_isnt_kept_twice() {
    let b = Bench::new(&["INBOX", "Sent"], "").await;
    let mut acc = b.app.account("w").unwrap();
    acc.smtp = "smtp.office365.com:587".into();
    b.app.save_account(acc).unwrap();
    b.pass().await;
    b.app.mail.place_account("w").unwrap();
    // The app saves its copy; the provider keeps its own, a moment later.
    b.app.mail.append(b.folder("Sent"), &raw("hello"), &["\\Seen".into()], now()).unwrap();
    b.pass().await;
    b.put("Sent", "hello", 0);
    b.pass().await;
    b.app.mail.waited();
    b.pass().await;
    b.holds("Sent", &["hello"]);
    assert_eq!((b.asked("APPEND"), b.app.mail.pending_ops("w").0), (0, 0));

    // Not one of its own (an old one brought in): it goes, later.
    b.app.mail.append(b.folder("Sent"), &raw("import"), &[], now()).unwrap();
    b.pass().await;
    assert!(b.asked("APPEND") == 0 && b.app.mail.next_due("w").is_some());
    b.app.mail.waited();
    b.pass().await;
    b.holds("Sent", &["hello", "import"]);
}
