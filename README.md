# valet

One server, one password, for all your mailboxes and your calendar, used from
the native apps of every device.

- **Calendar** (CalDAV): Apple Calendar, DAVx⁵ on Android, Thunderbird,
  GNOME/Evolution, and valet's own calendar page. Every event gets the alerts
  you chose, stored in the event itself, so they ring natively everywhere,
  even offline; on valet's Android app, they can ring like an alarm or
  notify. Birthdays have their own list and form, with the age they turn.
  An event's online meeting (Google Meet, Teams, Zoom, Webex, Jitsi,
  Whereby, GoTo, FaceTime, Slack huddles…) is found, so its card has a
  *Join* button: from the calendar's own conference properties
  (`X-GOOGLE-CONFERENCE`, `CONFERENCE`, Teams'), else the first link to the
  meeting itself (not the service's help or options pages) in its URL,
  place or notes, through Outlook's Safe Links and Google's redirects.
- **Mail** (IMAP + SMTP): valet logs in to each of your mailboxes (Gmail,
  IONOS, Microsoft 365…), keeps a copy, and serves them all as one account,
  with one tree of folders you shape yourself (see [Folders](#folders)).
  What you do in your mail app (read, flag, move, delete, file)
  reaches the provider; what happens at the provider reaches your apps, at
  once for inboxes (IDLE). A change the provider refuses is tried again for
  about a day, then undone here too, and the *Mail* page says so; whenever valet
  logs in again, it also fetches what it should have and doesn't. Mail you send
  goes out through the account it is from, chosen by its From address.
- **Invitations** arriving in an inbox land in the calendar (an "Invitations"
  calendar until answered), and can be answered from valet's Invitations page,
  which names the events each one would overlap: the organizer gets the reply
  from the account the invitation came to. Answering, you pick the calendar
  it goes in and, if you like, the alert pattern it follows. It shows those not answered yet,
  for events still to come (repeating ones while they go on, with how they
  repeat and when next), and searches and filters them all like the mail.
  An organizer moving or calling off one time of a repeating event changes
  that one only; it is answered by itself.
  *Ignore* takes one off the calendar without telling the organizer; its
  later versions (the event moved), and the same invitation come to another
  of your accounts, stay ignored. Accepted or declined in a calendar app instead
  (on the phone), it is answered too: valet emails the organizer half a minute
  later, unless the app did so through valet. If that can't be sent for a day,
  the invitation waits again.

- **Webmail** on valet's own site, from any browser: your tree of folders
  (and every account's own folders), search as you type (each word as the
  start of one, all of them, accents and case aside: `factur` finds *Facture*,
  `reunion` *Réunion*; in milliseconds, from an index valet keeps), a Filter menu (read, unread or
  new: what the app's badge counts, see [The apps](#the-apps); starred, from or to someone, suggested from the folder's mail as you type,
  with attachments, invitations, a date range; in *All mail*, hiding Spam and
  Trash; the filters on show as chips under the search, each removed with its
  ✕), reading, *Not spam* (back to the account's inbox), and writing with
  formatting (reply, reply all, forward, attachments), To, Cc and Bcc completing
  the address being typed from the people you've written to (first) or heard
  from, and checked as you write for spelling and grammar in English and French
  (German too, if asked), each paragraph in its own language (see
  [Spelling and grammar](#spelling-and-grammar)). What you write is saved
  as a draft in the account's Drafts folder every few seconds, so it carries on
  from another device or app, and once more when you press Send: a message that
  can't go stays in Drafts with its attachments, and one that goes does so once,
  even if you leave the page. Images can be pasted into the text (up to 60 MB in
  all with the attachments). Folders can be created, renamed and deleted, here
  or from a mail app, and the provider follows. It works on the same copy as the mail
  apps, so read, flagged, moved and deleted messages match everywhere. HTML
  mail is shown in a frame where nothing runs, and remote images (which tell
  senders you opened a message) stay blocked until asked for. An open list
  follows the mail by itself: what comes in, or is read, flagged or deleted
  from any app, shows without reloading. It shows 50 messages, and the next
  50 as it is scrolled down, up to 1,000 (then *Older →*); its address says
  how far, so reloading, going back, or closing a message read from it shows
  as many. *Refresh* asks the providers now,
  the folder shown first (from *All mail*, every folder), for what they don't
  push (folders other than inboxes), and says what came of it.

## Folders

Mail apps and the webmail show one tree of folders, the same everywhere. Each
folder of it gathers real folders of any of the accounts: one *Spam* shows the
spam of all of them, one *Sent* everything sent, and *Work → Clients → Acme*
can gather a folder of two accounts. The first time an account syncs, its
folders go in the tree:

1. `INBOX`: every account's inbox;
2. *Drafts*, *Sent*, *Archive*, *Spam*, *Trash*: the folders the provider
   flags for that use (or, if it flags none, named like it: `Junk`, `Sent
   Items`, `Corbeille`…). Mail apps see these as their special folders;
3. *All mail*, between *Archive* and *Spam*: the mail of every folder of every
   account, Spam and Trash too, to find what was filed where you didn't
   expect. It chooses no folders, so folders made later are in it too, and
   mail can't be moved or saved into it. In the webmail, a message kept in
   several folders of its account shows once, Spam and Trash are tagged on
   their rows (the Filter menu can hide them), and it has no unread count:
   the inbox has one. Mail apps see it as their All Mail (`\All`), each copy
   listed. Deleted, it stays so until *Reset to the default tree*;
4. the other folders, nested as they are; folders with the same path in
   several accounts together.

The webmail's *Edit folders* page changes it: create, rename, nest (drag and
drop, or arrows), delete, and choose what each folder gathers and its special
use; *Reset to the default tree* builds it again. Folders made later at the
provider wait there, under *Folders not in your tree*. Mail apps can create,
rename, move and delete tree folders too; that's valet's own, nothing changes
at the providers.

Mail filed into a tree folder (moved, or saved by an app, like sent mail
into *Sent*) goes to the real folder it gathers **in the message's own account**
(for saved mail, the account its From address is); a message never changes
account. If the folder has none in that account yet, valet makes one at the
provider, named after it. Deleting moves to the Trash of the message's account.

Each account's real folders stay reachable under `Accounts/<Account>/…`
(collapsed under *Accounts* in the webmail); there, folders are made, renamed
and deleted at the provider.

### Mail rules

*Mail rules* in Settings send new inbox mail from a sender
(`someone@acme.com`, or `@acme.com` for a domain and its subdomains) straight
to a folder of the tree: an address's own rule first, then the closest
domain's. A message's *Make a rule…*, under its sender, makes one from it,
for its address or domain, and moves it along unless unticked; what the
sender's rule is shows there too. New rules can also move what's already in
the inboxes from that sender, and a rule's button, which says how many, does so later. The move happens at the provider too, and a rule covers every
account, each message going to the folder in its own account (made there if
needed). Mail filed this way doesn't notify or count on the badge; invitations
in it still reach the calendar. Rules look at the From header, which senders
can fake, and otherwise only at mail arriving from then on. A message moved back from
valet stays in the inbox; moved back directly at the provider, it looks new, so
the rule files it again. If a rule's folder is deleted, the rule waits for
another and its mail stays in the inbox.

## Alert patterns

A pattern is a named, reusable set of alerts with a tag: *Meeting* (`#meeting`)
12 min and 2 min before, *Flight* (`#flight`) 1 day and 3 h before, *Silent*
(`#silent`) none. For each event, the first of these that applies wins:

1. a `#tag` in the event's title, typed in any app (`Lyon #flight`);
2. the pattern chosen for that event on valet's Events page, or when
   answering its invitation;
3. alerts set by hand in a calendar app, kept exactly as they are (Apple
   Calendar's automatic default alerts don't count);
4. the calendar's default pattern, one for timed events and one for all-day
   events.

Editing a pattern or a default updates every event concerned; apps pick the
change up at their next sync. Alerts valet adds carry `X-VALET:<tag>`.

Alerts are typed as `12m, 2m` (before the start), `1d 3h`, `+30m` (after it),
or, for all-day events (which start at midnight), a clock time: `9:00` is 9 am
that day, `1d 18:00` is 6 pm the day before.

### Birthdays

The calendar's 🎂 button lists them, the next first ("Tomorrow · turns 37"),
searched as typed; *+ Add* (or a click on one) gives a name, a day and month,
and the age now or the birth year: either fills the other, both may stay
empty (then no age is said), and the next one is said with its age, to
check. Each is a yearly all-day event in a *Birthdays* calendar (so every app
shows it), marked `X-VALET-BIRTHDAY` with its year; 29 February falls on the
28th in other years. The calendar and the agenda say the age it turns.

The first one makes the calendar, with the *Birthday* pattern (`#birthday`)
for its all-day events: a notification on valet's Android app at 18:00 the
day before and at 8:00 on the day ("🎂 Ann turns 37", Tomorrow / Today).
Change its alerts, as many as you like, in Settings → Alert patterns.

## Web UI

At the server's root, with the same password. The bar holds the everyday
things: **Mail** (the webmail), **Calendar** (month, week and day views of
every calendar, repeating events included; events are added, edited and
deleted there, and reach every app at its next sync; *Skip this one* takes
one time of a repeating event off, alerts included and in every app, the
others staying: it still shows, faded, with *Refused or skipped* ticked, to
put it back), and **Invitations**
(events waiting for an answer). **Settings** holds the rest: the time zone
every page shows times in (Paris unless changed; hovering a time names its
zone, and the device's own time when it is set to another), how long a
search waits once typing stops (100 ms unless changed), mail accounts
(an address out of service can *stop syncing, keep the mail*: its mail
stays readable everywhere, in the combined folders too, while valet no
longer logs in to it or sends from it, and changes to its mail stay in
valet; *Sync again* undoes it), [mail rules](#mail-rules), calendars and their default patterns, alert patterns, the Android app's alarm screen, the alerts of each
event, `.ics` import (Google, Outlook, IONOS exports; importing again updates
instead of duplicating), how to connect each app, and the tokens that let a
device read the [agenda](#the-agenda).

On a phone, a message opens full screen: a bar at the top to go back (the
phone's Back button too), one at the bottom with Reply, Archive and Delete,
the rest under More. Its subject shows at once while the rest comes; the
first few unread messages are fetched ahead, so they open at once (remote
images still wait to be asked for, so senders aren't told).

## The apps

The site installs as an app (a PWA): Chrome, Edge or Brave offer to install
it, Safari on a Mac has File → Add to Dock, and phones Add to Home Screen. Its
service worker keeps the pages you open and the calendar from a month back to
six months ahead, so they stay readable offline (marked so; changes wait for a
connection). Logging out forgets them.

**Notifications of new mail**: turn them on per device in Settings →
Overview → Notifications (on an iPhone or iPad, from valet added to the Home
Screen). Each message come into an inbox, unread, shows at once: who it's
from, the subject and its first words, with *Mark as read*; several at once
make one notification. The app's badge (on a Mac, in the Dock) counts that
new mail while it is unread in its inbox: read, filed or deleted, from any
app, it no longer counts, and older unread mail never does. While valet is
open, on any page, even in the background, it follows within a second or two;
closed, the next push or opening valet sets it right. The notifications of mail
read, filed or deleted since, from any app, close the same way. They come by Web Push, encrypted for the browser
through its vendor's push service (valet makes its own VAPID key, kept in
`valet.db`). The same page lists the devices where they're on; logging out
on a device stops its notifications.

**Android**: `android/` is valet's own app, the same site in a window plus
what a site can't do: **alarms that ring** (full screen over the lock screen,
until stopped or snoozed; the app plays the alarm sound and vibrates itself,
as a clock does, so Android can't silence them like a notification) for the alerts of patterns set to *Ring like an
alarm*, and **reminders**, plain notifications, for those set to *A
notification* (like [birthdays](#birthdays)). The phone sets them a week ahead
from valet's list, so they go off offline too. It holds a connection to valet, which says at once
when events, patterns or the alarm screen change, or mail comes in, and the phone then asks for them:
push, without Google or Firebase. It shows as a silent notification, *Connected to valet* (its
category can be turned off), and stays up while the phone sleeps once valet's battery use is
*Unrestricted* (the app asks once). valet pings it as often as the network needs to keep a quiet
connection, learned per kind of network, from every 9 minutes down to every 2. The phone also looks every
quarter of an hour (with its look for new mail, the phone asleep too), after a restart, and when a page
opens, so a change reaches it within about 17 minutes even when the connection is down. How the alarm screen looks is set in Settings →
**Alarm screen**, the same for every alarm: a background (a picture, a GIF or a
video, played without sound), framed by dragging it on a preview the phone's
shape and zooming (it always fills the screen, whatever the phone); how much
it is darkened; the Stop and Snooze buttons' colours; and how long Snooze
waits, its ▾ listing the other lengths (1, 2, 3, 5, 10, 20, 30, 45 minutes,
1 hour). The phone keeps a copy of the background, so alarms show it offline.
Alarms due at the same minute each ring, one after the other on the screen. After
a restart they ring before the phone is unlocked too, snoozed ones included; those
whose time passed while it was off ring at once if the event is still to come (or
the alarm was due less than ten minutes before), and the others are told in a
notification. Logged out of valet, nothing can ring: the phone says so. (A login
lasts a year from the last page opened.)
And **notifications of new mail**, as above: its
window can't receive Web Push, so it is told on that connection (or asks every
quarter of an hour), which needs no Google account or Firebase. A message read, filed or
deleted elsewhere (on the computer, in another mail app) takes its notification away at once,
told on that connection too (Android's settings for the
app turn them off: Notifications → New mail). It needs no Play Store and no
developer account:

```sh
android/install.sh                 # builds, and installs on the phone if it doesn't have this build yet
```

It finds the phone plugged in (*USB debugging* on, in Developer options) or
over Wi-Fi: turn on *Wireless debugging* there, and pair once with *Pair device
with pairing code* and `adb pair <ip:port> <code>`; after that, with wireless
debugging on and the phone on the same network, adb finds it alone. Or build
with `./gradlew assembleDebug` (Android Studio's JDK) and copy
`app/build/outputs/apk/debug/app-debug.apk` to the phone to open it.

At first launch it asks for valet's address. The pages come from valet, so
only changes to `android/` need installing again: each commit touching it is a
new build number. Updates must be signed with the same key (the debug key in
`~/.android/`), or the app has to be removed first.

**Linux desktop**: `desktop/` is valet's own window there, as `android/` is
on a phone: the site in a window that the desktop frames like every other
(a browser's app window gets either that or its launcher's Mail, Calendar and
Write switching the open window, never both). One valet runs at a time:
`valet-desktop calendar` brings the open window forward on the calendar.
Closing the window keeps valet running, to tell of **new mail** as the Android
app does (it asks every minute: the window can't receive Web Push; a
notification closes once its mail is read, filed or deleted, from any app), and
Ctrl+Q quits; `valet-desktop --background` starts it hidden, with the session.
Links in mail open in the browser, downloads go to Downloads. It asks for
valet's address the first time (or `--server`, or `VALET_URL`). It runs
under X11 (XWayland) so that the desktop draws its frame, and brings its
window forward through COSMIC's own protocols (COSMIC ignores X11's).

```sh
cd desktop && cargo build --release   # needs WebKitGTK 4.1, GTK 3 and libsoup 3
```

`valet.desktop` and `valet.png` are its launcher and icon, for
`~/.local/share/applications` and an icon theme.

## The agenda

What's on between two dates, for something outside valet, like a desktop bar
(Quickshell, Waybar…):

```sh
curl -H "Authorization: Bearer valet_…" "https://mail.example.com/api/agenda?from=2026-11-14&days=7"
```

`from` is a day (today unless given) and `days` how many (1 unless given, at
most 62), midnight to midnight in the zone of the settings. It answers
`{"from", "days", "zone", "events"}`, the events being every occurrence that
overlaps those days, by start (repeats expanded, moved ones where they went,
deleted and cancelled ones left out), each with:

| Field | |
|---|---|
| `id` | the event's UID (the occurrences of a series share it) |
| `title` | |
| `start`, `end` | `2026-11-14T09:00:00+01:00`, in the zone of the settings; for all-day events a date, `end` being the day after the last |
| `allDay` | |
| `calendar`, `color` | its calendar's name and colour |
| `location` | when it has one |
| `url` | opens it on valet's calendar page (the app, where installed) |
| `pending` | an invitation not answered yet |
| `join` | the link that joins its online meeting, when it has one (see Calendar, above) |

Each device gets its own token, made in Settings → *Agenda tokens* and shown
that once (valet keeps only its SHA-256), revoked there; the page says when each
was last used. A token reads the agenda and the unread count
(`GET /mail/badge.json`) and nothing else: no mail, no CalDAV, no changes,
unless it is let read mail (below). Logged in, the browser reads it too.

### The latest mail

A token can be let read mail, when it is made (*Can read mail*) or later from
the list of tokens; those made before can't until then. It is for a bar that
shows a sign-in code without opening valet, and whoever has such a token reads
what comes in, password resets included.

```sh
curl -H "Authorization: Bearer valet_…" "https://mail.example.com/mail/recent.json?limit=15"
```

It answers `{"badge", "messages"}`: the badge as `/mail/badge.json` gives it,
and the latest messages of the inboxes (what the inbox page lists), newest
first, `limit` of them (15 unless given, at most 50). Reading them there
doesn't mark them read; `POST /msg/<id>/seen` with the same token does, for a
message's `id` (the only change such a token can make). Each has:

| Field | |
|---|---|
| `id` | the message (its row in its account's inbox, as `/msg/<id>` takes it) |
| `account` | its account's name |
| `from`, `address` | the sender's name (the address when there's none) and address |
| `subject` | |
| `date` | unix seconds |
| `unread` | |
| `preview` | its text on one line (HTML-only mail turned to text), cut at about 1500 characters |
| `url` | opens it beside the inbox, as a notification does |

A token that reads the agenda only gets 403 (`{"error": "this token can't read
mail"}`), none or a bad one 401. `POST /mail/refresh` takes such a token too:
it asks every account to check its inbox now, and answers once they have
been through their folders, or after 30 seconds.

The calendar page, CalDAV and the agenda find occurrences the same way
(`calendar::occurrences_in`): RRULE, RDATE and EXDATE in the event's own zone
(its TZID, so 9:00 stays 9:00 across daylight saving), overrides by
RECURRENCE-ID (moved, changed, or cancelled: deleted), all-day events as dates.

## Configuration

All through the environment:

| Variable | |
|---|---|
| `VALET_PASSWORD` | the one password (at least 12 characters), for the web UI and the apps |
| `VALET_USER` | the user name apps log in with (default `valet`) |
| `VALET_ADDRESSES` | more addresses of yours, comma-separated, for invitations (the accounts' own addresses count already) |
| `DATA_DIR` | where `valet.db` (calendar) and `mail.db` live (default `data`) |
| `LISTEN` | web UI and CalDAV, default `0.0.0.0:8080` |
| `IMAP_LISTEN` | default `0.0.0.0:1143` |
| `SMTP_LISTEN` | mail submission, default `0.0.0.0:1587` |
| `VALET_SPELL` | languages checked as you write: `en`, `fr`, `de` (default `en,fr`); `off` turns it off. English and French take about 300 MB of memory, German about 280 MB more |

valet speaks plain HTTP, IMAP and SMTP: put it behind something that adds TLS
(façade does, for the web and, with `--tls-port`, for the mail ports).

### Mail accounts

Added, edited and removed on the Mail page, and kept in `mail.db`. Gmail,
IONOS and Microsoft 365 are presets: type the address and the password; any
other provider takes its IMAP and SMTP servers. valet logs in to both servers
before saving, so a wrong password is caught there. Each account has:

| Field | |
|---|---|
| name | the folder mail apps show for the account |
| address, other addresses | what the account may send as |
| IMAP, SMTP servers | `host:port`; IMAP is SSL/TLS; SMTP port 465 is SSL/TLS, others STARTTLS |
| login | if it isn't the address |
| mail since | the day valet keeps its mail from (empty, the default: all of it) |
| attachments since | the day valet keeps attachments from; older mail is kept without them, their names still shown (empty, the default: all of them) |
| folders to leave out | provider folders, by name |

A folder's first sync brings its last 30 days, to show soon; its older mail
follows, newest first, at most 1.5 GB a day per account (Gmail stops an
account's IMAP for the day past about 2.5 GB). The Mail page tells how far it
has got, and what each account's mail takes here. Mail is kept compressed
(about a fourth of its size for text; attachments, already compressed, lose
the third their encoding adds).

Settings → Storage shows what valet's data takes, in all (each account,
then calendars and indexes) and in each account by kind (text, attachments,
Spam and Trash), and can email you, from an account to its own address, once
the data reaches 90% of a size you set (checked hourly; again only after it
went back under 80%).

A later *mail since* or *attachments since* date removes what it leaves out
from valet, once confirmed: the page says how many messages and attachments
go, and the room it frees. It all stays at the provider: an earlier date
fetches it again.

Gmail needs an app password (myaccount.google.com/apppasswords, with 2-step
verification on). Its "All Mail", "Important" and "Starred" views are left out:
they only repeat other folders (valet's own *All mail* shows everything).

**Microsoft 365** only accepts OAuth. The preset uses Thunderbird's public
client (organisations that allow Thunderbird allow it), whose redirect URI is
`https://localhost`: press *Log in to Microsoft* on the Mail page, and once the
browser ends on a page that doesn't load, paste its address into the Mail page.

Accounts used to come from a `VALET_ACCOUNTS` variable (a JSON list of the same
fields); if it is set when valet has no account yet, they are imported once.

## Running it on façade

```sh
facade app create valet --git https://github.com/Sigma-studios/valet \
  --rust-bin valet --port 8080 --domain mail.example.com --volume data:/data --memory 1024 \
  --tls-port 993:1143 --tls-port 465:1587
facade env set valet DATA_DIR=/data VALET_USER=me --public
facade env set valet VALET_PASSWORD   # read from stdin
facade deploy valet
```

Then add the mailboxes on the Mail page.

Mail apps then use `mail.example.com`, IMAP on 993 and SMTP on 465, both
SSL/TLS, with valet's user name and password (the Connect apps page lists it
all).

## Spelling and grammar

What is written in the webmail is checked a moment after typing stops: spelling
mistakes are underlined in red, grammar in blue, and a click on one offers its
corrections (or to ignore that word). Quoted mail is left alone, and so are
names, acronyms and units. It runs inside valet, nothing leaves the server:
LanguageTool's rules (about 5,300 for French, 5,700 for English, 5,500 for German) ported to Rust
by [nlprule](https://github.com/bminixhofer/nlprule) (its pull request #92,
with valet's fixes, in `vendor/nlprule`), on data compiled from LanguageTool
6.5 and kept compressed in `spell/` (see `spell/README.md`). The languages load
in the background in a few seconds after valet starts; they take about 300 MB
of memory for English and French together (`VALET_SPELL` to choose or turn it
off), and a check takes some tens of milliseconds.

## CalDAV layout

| Path | |
|---|---|
| `/.well-known/caldav` | redirects to `/dav/` |
| `/dav/principal/` | the user |
| `/dav/cal/` | calendar home |
| `/dav/cal/<id>/` | a calendar (`GET` exports it as one `.ics`) |
| `/dav/cal/<id>/<name>.ics` | one event, with its recurrence exceptions |

Supported: PROPFIND, PROPPATCH, MKCALENDAR (and extended MKCOL), GET, PUT,
DELETE with ETags, and the `calendar-query`, `calendar-multiget` and
`sync-collection` reports. `calendar-query` honours a VEVENT `time-range`
(the events with an occurrence in it; all-day ones are days in the zone of
the settings), and `calendar-data` an `expand` (RFC 4791 9.6.5: each
occurrence on its own, with its RECURRENCE-ID, times in UTC); other filters
(on properties, text) are not applied, so the answer may hold more. Calendars hold events only (no tasks). There is no
server-side scheduling (RFC 6638), but an invitation answered in an app is
answered for good: see Invitations, above.

## Developing

```sh
cargo test
VALET_PASSWORD='a long test password' cargo run   # http://localhost:8080
```

Locally, mail apps connect to `localhost` on 1143 (IMAP) and 1587 (SMTP)
without encryption. For a test provider without encryption (a local
GreenMail, say), import an account with `"tls": false` through `VALET_ACCOUNTS`.

End-to-end tests run valet against GreenMail, in a scratch directory holding
`gm/greenmail-standalone-2.1.14.jar` (from Maven Central), with Java and
Python with `requests` (and `websocket-client` for the browser checks; `PYTHON=…` picks the interpreter):

```sh
cargo build
e2e/run_mail_e2e.sh <dir>   # IMAP; leaves <dir>/mdata for run_ui.sh
e2e/run_ui.sh <dir>         # the tree editor's routes
e2e/run_webmail.sh <dir>
e2e/run_calendar.sh <dir>   # the calendar page, the app and the agenda (tokens, CalDAV alike); with Chrome, also in a headless Chrome, offline included
e2e/run_notify.sh <dir>     # new mail told; CHROME_PUSH=1: real Web Push in a headless Chrome (needs the internet)
e2e/run_addresses.sh <dir>  # completing addresses in the composer, the route and in a headless Chrome
e2e/run_spell.sh <dir>      # spelling and grammar: the API, then underlines and corrections in a headless Chrome
e2e/run_alarm_screen.sh <dir>  # the Android app's alarm screen: framing a picture, GIF or video in a headless Chrome (needs ffmpeg)
```
