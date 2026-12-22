"""The webmail with the tree, against GreenMail; with a scratch directory
given and Chrome there, the list's Filter menu in a headless Chrome.

  webmail_e2e.py [<dir>]"""

import base64
import email.utils
import html
import imaplib
import os
import re
import smtplib
import socket
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
from urllib.parse import urlsplit

import requests

from common import (WEB, check, flash, gm_folders, gm_imap, gm_subjects, members_on_page, message, node_id, q, rows,
                    subjects, valet_imap, wait)


def status(m, name):
    typ, data = m.status(q(name), "(MESSAGES)")
    return int(data[0].split(b"MESSAGES ")[1].rstrip(b")")) if typ == "OK" else -1


def main():
    from common import web
    m = valet_imap()
    wait(lambda: status(m, "Spam") == 2 and status(m, "INBOX") == 4, "both accounts synced into the tree")
    s = web()
    inbox, spam = node_id(s, "INBOX"), node_id(s, "Spam")
    stays_logged_in(s)

    side = s.get(f"{WEB}/box/{inbox}").text
    check('<details class="accounts" id="accounts">' in side, "Accounts is closed by default")
    check('<optgroup label="Accounts › Org">' in side and "Edit folders" in side, "the phone menu lists the tree, then each account")
    # Refresh: a message in a folder IDLE doesn't watch shows at once.
    check('class="refresh"' in side, "the list has a Refresh button")
    g = gm_imap("org")
    g.append("Projects", None, None, message("fresh-one", to="org@local.test"))
    g.logout()
    r = s.post(f"{WEB}/mail/refresh")
    check(r.ok and r.json()["done"], f"Refresh waits for every account's pass: {r.text}")
    check("fresh-one" in rows(s, node_id(s, "Projects")), "the new message is listed when it answers")
    # From the folder shown: it is synced right after the inboxes, and told.
    g = gm_imap("org")
    g.append("Projects", None, None, message("fresh-two", to="org@local.test"))
    g.logout()
    r = s.post(f"{WEB}/mail/refresh", params={"folder": node_id(s, "Projects")})
    check(r.ok and r.json() == {"done": True, "failed": [], "waiting": []}, f"Refresh of a folder answers: {r.text}")
    check("fresh-two" in rows(s, node_id(s, "Projects")), "the folder shown is in sync when it answers")
    check('data-folder="' in s.get(f"{WEB}/box/{inbox}").text, "the button names the folder shown")
    in_box = rows(s, inbox)
    view = s.get(f"{WEB}/msg/{in_box['hello-1']}").text
    check('<optgroup label="Your folders">' in view and '<optgroup label="Accounts › Test">' in view, "Move to… offers the tree, then the account's folders")

    # Moving into a node: the message's own account's folder there.
    r = s.post(f"{WEB}/msg/{in_box['hello-1']}", data={"action": "move", "to": str(spam), "back": str(inbox)})
    check(flash(r)[0] == "Moved.", "move hello-1 into Spam")
    wait(lambda: "hello-1" in gm_subjects("test", "Spam"), "it is in Test's Spam at GreenMail")

    # Into a new, empty node: the folder is made in the message's account.
    s.post(f"{WEB}/tree", data={"name": "Receipts", "parent": ""})
    receipts = node_id(s, "Receipts")
    r = s.post(f"{WEB}/msg/{in_box['hello-2']}", data={"action": "move", "to": str(receipts), "back": str(inbox)})
    check(flash(r)[0] == "Moved.", "move hello-2 into the new Receipts")
    check("Receipts" in gm_folders("test") and "Receipts" not in gm_folders("org"), "Receipts made in Test only")
    wait(lambda: "hello-2" in gm_subjects("test", "Receipts"), "with the message, at GreenMail")
    check("hello-2" in rows(s, receipts), "the node lists it")

    real = members_on_page(s, receipts)
    r = s.post(f"{WEB}/msg/{in_box['hello-3']}", data={"action": "move", "to": str(real[("Org", "Projects")]), "back": str(inbox)})
    check(flash(r)[1], "no moving to another account's folder")

    # "Make it in every account".
    r = s.post(f"{WEB}/tree/{receipts}", data={"action": "create_all"})
    check(flash(r)[0] == "Made in Org." and "Receipts" in gm_folders("org"), "Make it in every account: Org's Receipts")
    check(members_on_page(s, receipts) and "Make it in every account" not in s.get(f"{WEB}/tree?node={receipts}").text, "nothing left to make")

    # Deleting from a node: to the message's account's Trash (Test has one, Org none).
    in_spam = rows(s, spam)
    r = s.post(f"{WEB}/msg/{in_spam['spam-test']}", data={"action": "delete", "back": str(spam)})
    check(flash(r)[0] == "Moved to the Trash.", "delete spam-test from the Spam node")
    wait(lambda: "spam-test" in gm_subjects("test", "Trash"), "it is in Test's Trash at GreenMail")
    r = s.post(f"{WEB}/msg/{in_spam['spam-org']}", data={"action": "delete", "back": str(spam)})
    check(flash(r)[0] == "Deleted.", "Org has no Trash: deleted for good")
    wait(lambda: "spam-org" not in gm_subjects("org", "Spam"), "gone from Org's Spam")

    # Drafts go to the From account's Drafts, and show in the Drafts node.
    form = {"from": (None, "org@local.test"), "to": (None, "x@y.z"), "subject": (None, "draft-1"), "html": (None, "<p>hi</p>")}
    r = s.post(f"{WEB}/compose/draft", files=form)
    check(r.ok and r.json()["draft"], "save a draft from org@local.test")
    wait(lambda: "draft-1" in gm_subjects("org", "Drafts"), "it is in Org's Drafts at GreenMail")
    check("draft-1" in subjects(m, "Drafts") and "draft-1" in rows(s, node_id(s, "Drafts")), "and in the Drafts node")

    # A folder made at the provider waits to be added.
    g = gm_imap("test")
    g.create("Later")
    g.append("INBOX", None, None, message("wake-up"))  # IDLE on the inbox: valet looks again
    g.logout()
    wait(lambda: "Test › Later" in s.get(f"{WEB}/tree").text, "Later shows among the folders not in the tree")
    r = s.post(f"{WEB}/tree/add/{members_on_page(s, receipts)[('Test', 'Later')]}")
    check(flash(r)[0] == "Added." and node_id(s, "Later"), "Add to the tree")

    # Reading beside the list.
    g = gm_imap("test")
    for i in range(3):
        g.append("INBOX", None, None, message(f"bulk-{i}"))
    g.logout()
    s.post(f"{WEB}/mail/refresh")
    in_box = rows(s, inbox)
    b0, b1, b2 = in_box["bulk-0"], in_box["bulk-1"], in_box["bulk-2"]
    listed = f"/box/{inbox}?page=0"
    page = s.get(f"{WEB}{listed}&open={b0}").text
    check('class="readcol"' in page and "<h1>bulk-0</h1>" in page and 'value="archive"' in page, "a message opens beside the list, with Archive among its actions")
    check(re.search(rf'<div class="row open">\s*<label class="pick"><input type="checkbox" name="id" value="{b0}"', page), "its row is marked open, and read")
    r = s.post(f"{WEB}/msg/{b0}", data={"action": "flag", "back": str(inbox), "list": listed}, allow_redirects=False)
    check(r.headers["location"] == f"{listed}&open={b0}", "an action there comes back to the list, the message still open")
    r = s.post(f"{WEB}/msg/{b0}", data={"action": "flag", "list": "https://evil.example/box/1"}, allow_redirects=False)
    check(r.headers["location"].startswith("/msg/"), "a list address that isn't valet's is ignored")

    # Several at once.
    bulk = lambda action, *ids: s.post(f"{WEB}/box/{inbox}/bulk", data=[("back", listed), ("action", action)] + [("id", str(i)) for i in ids])
    check(flash(bulk("unseen", b0, b1))[0] == "Marked 2 messages unread.", "mark two unread")
    check(flash(bulk("seen", b0, b1))[0] == "Marked 2 messages read.", "and read again")
    check(flash(bulk("archive", b0, b1))[0] == "Archived 2 messages.", "archive two")
    check(node_id(s, "Archive") and "Archive" in gm_folders("test"), "Test had no Archive: one is made, in the tree and at the provider")
    wait(lambda: {"bulk-0", "bulk-1"} <= set(gm_subjects("test", "Archive")), "they are in Test's Archive at GreenMail")
    check("bulk-0" not in rows(s, inbox) and "bulk-0" in rows(s, node_id(s, "Archive")), "out of the inbox, in the Archive folder")
    check(flash(bulk("delete", b2))[0] == "Moved 1 message to the Trash.", "delete one")
    wait(lambda: "bulk-2" in gm_subjects("test", "Trash"), "it is in Test's Trash at GreenMail")
    check(flash(bulk("archive"))[1] == "No message selected.", "nothing ticked: said so")
    # Fetched ahead by the list's script: the message's part only, not marked read; then marked read.
    g = gm_imap("test")
    g.append("INBOX", None, None, message("ahead"))
    g.logout()
    s.post(f"{WEB}/mail/refresh")
    ahead = rows(s, inbox)["ahead"]
    unread = lambda: bool(re.search(rf'<div class="row unread">\s*<label class="pick"><input type="checkbox" name="id" value="{ahead}"', s.get(f"{WEB}{listed}").text))
    part = s.get(f"{WEB}{listed}&open={ahead}&fragment=1").text
    check(part.startswith('<div class="readcol" data-subject="ahead">') and "<h1>ahead</h1>" in part and 'class="folders"' not in part, "a message's part alone, for the list's script")
    check(unread(), "fetching it ahead doesn't mark it read")
    check(s.post(f"{WEB}/msg/{ahead}/seen").status_code == 204 and not unread(), "opening it does")
    page = s.get(f"{WEB}{listed}&open={in_box['wake-up']}").text
    check(re.search(rf'<div class="row open">.*?<a class="link" href="{re.escape(listed)}"', page.replace("&amp;", "&"), re.S), "the open message's row closes it")

    # An invitation ignored: no answer sent, off the calendar, not waiting.
    # Meanwhile, an event at the same time is named on it.
    r = s.post(f"{WEB}/calendar/event", data={"calendar": "", "title": "Dentist", "start_date": "2099-11-05", "start_time": "11:30",
                                              "end_date": "2099-11-05", "end_time": "12:30", "tz": "Europe/Paris", "repeat": "none"})
    check(r.ok, f"an event at the invitation's time: {r.text}")
    invite = (
        "From: Org <org@local.test>\r\nTo: test@local.test\r\nSubject: Invitation: Planning\r\nMessage-ID: <ignore-me@e2e>\r\nMIME-Version: 1.0\r\n"
        "Content-Type: text/calendar; method=REQUEST; charset=utf-8\r\n\r\n"
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:ignore-me@e2e\r\nDTSTART:20991105T100000Z\r\n"
        "DTEND:20991105T110000Z\r\nSUMMARY:Planning\r\nORGANIZER:mailto:org@local.test\r\n"
        "ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:test@local.test\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    ).encode()
    g = gm_imap("test")
    g.append("INBOX", None, None, invite)
    g.logout()
    wait(lambda: "Planning" in s.get(f"{WEB}/invitations").text, "the invitation is waiting")
    planning = lambda: [e for e in s.get(f"{WEB}/calendar/month/2099-11").json()["events"] if e["title"] == "Planning" and not e.get("refused")]
    check(planning() and planning()[0]["calendar"] == "invitations", "in the Invitations calendar meanwhile")
    dentist = [e for e in s.get(f"{WEB}/calendar/month/2099-11").json()["events"] if e["title"] == "Dentist"]
    check(planning()[0]["unanswered"] and not dentist[0]["unanswered"], "told apart as not answered yet; my own event isn't")
    card = s.get(f"{WEB}/invitations").text
    check(re.search(r"Overlaps <b>Dentist</b> <time[^>]*>05/11/2099 11:30</time>–12:30 \(Calendar\)", card), "it says what it overlaps, not itself")
    inv = re.search(r'action="/invites/(\d+)"', s.get(f"{WEB}/invitations").text).group(1)
    sent_before = len(gm_subjects("org", "INBOX"))
    r = s.post(f"{WEB}/invites/{inv}", data={"answer": "IGNORED", "calendar": ""})
    check(flash(r)[0] == "Ignored: the organizer isn't told.", "Ignore")
    page = s.get(f"{WEB}/invitations").text
    check("Nothing waiting" in page and ">ignored<" not in page, "no longer waiting, so not listed at first")
    page = s.get(f"{WEB}/invitations?status=answered").text
    check(">ignored<" in page and "Planning" in page and ">Answered<" in page, "listed as ignored among the answered, a chip saying so")
    check(not planning(), "off the Invitations calendar")
    time.sleep(2)
    check(len(gm_subjects("org", "INBOX")) == sent_before, "no answer reached the organizer")
    # The organizer moves it: the new version stays ignored, off the calendar.
    g = gm_imap("test")
    g.append("INBOX", None, None, invite.replace(b"Message-ID: <ignore-me@e2e>", b"Message-ID: <ignore-me-2@e2e>")
             .replace(b"DTSTART:20991105T100000Z\r\nDTEND:20991105T110000Z", b"DTSTART:20991105T110000Z\r\nDTEND:20991105T120000Z\r\nSEQUENCE:1"))
    g.logout()
    wait(lambda: len(re.findall(r">ignored<", s.get(f"{WEB}/invitations?status=answered").text)) == 2, "the update is recorded, as ignored")
    check(not planning() and "Nothing waiting" in s.get(f"{WEB}/invitations").text, "neither on the calendar nor waiting")

    # Another, accepted from its event's card in the calendar.
    g = gm_imap("test")
    g.append("INBOX", None, None, invite.replace(b"ignore-me@e2e", b"accept-me@e2e").replace(b"Planning", b"Retro"))
    g.logout()
    retro = lambda: [e for e in s.get(f"{WEB}/calendar/month/2099-11").json()["events"] if e["title"] == "Retro" and not e.get("refused")]
    wait(lambda: retro(), "the second invitation is on the calendar")
    check(retro()[0]["unanswered"] and retro()[0].get("invite"), "with the invitation to answer it")
    mail = retro()[0].get("mail")
    check(mail and "Invitation: Retro" in s.get(f"{WEB}/msg/{mail}").text, "and the mail it came in, to open")
    check(f'href="/msg/{mail}"' in s.get(f"{WEB}/invitations").text, "the invitations page links that mail too")
    check("invite" not in dentist[0], "an event of my own has none")
    # Its alerts: a pattern chosen while it waits is offered when answering, and kept as it moves.
    check(s.post(f"{WEB}/patterns", data={"name": "Retros", "tag": "retros", "alerts": "15m"}).ok, "a pattern for it")
    pid = next(p["id"] for p in s.get(f"{WEB}/calendar/month/2099-11").json()["patterns"] if p["name"] == "Retros")
    s.post(f"{WEB}/events/choice", data={"calendar": "invitations", "uid": "accept-me@e2e", "pattern": str(pid), "back": "/events"})
    check(retro()[0].get("alertBy") == "chosen" and retro()[0].get("alert") == pid, "chosen while it waits")
    check(re.search(rf'<option value="{pid}" selected>Retros</option>', s.get(f"{WEB}/invitations").text), "the answer form offers that pattern")
    r = s.post(f"{WEB}/calendar/invite", data={"invite": retro()[0]["invite"], "answer": "MAYBE?", "calendar": "calendar"})
    check(r.status_code == 422 and r.json()["error"] == "not answered: unknown answer", "an unknown answer is refused, as JSON")
    r = s.post(f"{WEB}/calendar/invite", data={"invite": retro()[0]["invite"], "answer": "ACCEPTED", "calendar": "calendar", "pattern": str(pid)})
    check(r.ok and r.json() == {"ok": True, "waiting": 0}, f"accepted from the calendar, nothing left waiting: {r.text}")
    check(retro() and retro()[0]["calendar"] == "calendar" and not retro()[0]["unanswered"] and "invite" not in retro()[0], "moved to the calendar picked, answered")
    check(retro()[0].get("alertBy") == "chosen" and retro()[0].get("alert") == pid, "its alerts still follow the pattern picked")
    wait(lambda: "Accepted: Retro" in gm_subjects("org", "INBOX"), "the organizer gets the answer")
    check(re.search(r"Retro.*?answered: accepted", s.get(f"{WEB}/invitations?status=all").text, re.S), "the Invitations page knows")
    # Its search and filters.
    titles = lambda **q: set(re.findall(r'<div class="card"><div[^>]*><div><b>([^<]*)</b>', s.get(f"{WEB}/invitations", params=q).text))
    check(titles(status="all") == {"Planning", "Retro"}, "all of them")
    check(titles(status="all", q="retro") == {"Retro"}, "searched by title")
    check(titles(status="all", q="org@local") == {"Planning", "Retro"} and not titles(status="all", q="nobody-at-all"), "searched by organizer")
    check(titles(status="all", **{"from": "org@"}) == {"Planning", "Retro"} and not titles(status="all", **{"from": "else@"}), "filtered by organizer")
    check(not titles(status="all", when="past"), "none past")
    check(not titles(status="weird") and "No invitation matches" not in s.get(f"{WEB}/invitations", params={"status": "weird"}).text, "an unknown status: the default")
    page = s.get(f"{WEB}/invitations", params={"status": "all", "q": "retro"}).text
    check('name="back" value="/invitations?q=retro&amp;status=all"' in page, "an answer comes back to the list as filtered")
    r = s.post(f"{WEB}/invites/{inv}", data={"answer": "IGNORED", "back": "/invitations?q=planning&status=all"}, allow_redirects=False)
    check(r.headers["location"].startswith("/invitations?q=planning&status=all&ok="), f"and does: {r.headers['location']}")
    r = s.post(f"{WEB}/invites/{inv}", data={"answer": "IGNORED", "back": "https://elsewhere.example/"}, allow_redirects=False)
    check(r.headers["location"].startswith("/invitations?ok="), "not elsewhere")

    # A third, ignored from its event's card in the calendar.
    g = gm_imap("test")
    g.append("INBOX", None, None, invite.replace(b"ignore-me@e2e", b"skip-me@e2e").replace(b"Planning", b"Standup"))
    g.logout()
    standup = lambda: [e for e in s.get(f"{WEB}/calendar/month/2099-11").json()["events"] if e["title"] == "Standup" and not e.get("refused")]
    wait(lambda: standup(), "the third invitation is on the calendar")
    sent_before = len(gm_subjects("org", "INBOX"))
    r = s.post(f"{WEB}/calendar/invite", data={"invite": standup()[0]["invite"], "answer": "IGNORED", "calendar": ""})
    check(r.ok and r.json() == {"ok": True, "waiting": 0}, f"ignored from the calendar, nothing left waiting: {r.text}")
    check(not standup(), "off the calendar")
    check(re.search(r"Standup.*?>ignored<", s.get(f"{WEB}/invitations?status=answered").text, re.S), "the Invitations page knows")
    time.sleep(2)
    check(len(gm_subjects("org", "INBOX")) == sent_before, "the organizer isn't told")

    # Invitations whose event is in no calendar stay in the month's feed,
    # flagged, for the page to draw when asked.
    refused = lambda t: [e for e in s.get(f"{WEB}/calendar/month/2099-11").json()["events"] if e["title"] == t and e.get("refused")]
    st = refused("Standup")
    check(st and st[0]["refused"] == "ignored" and st[0]["calendar"] == "" and not st[0]["unanswered"] and st[0].get("invite"), f"an ignored invitation, flagged: {st}")
    check(st[0].get("mail") and "Invitation: Standup" in s.get(f"{WEB}/msg/{st[0]['mail']}").text, "with the mail it came in")
    pl = refused("Planning")
    check(len(pl) == 1 and pl[0]["start"] == int(datetime(2099, 11, 5, 11, tzinfo=timezone.utc).timestamp()), f"as its latest version says: {pl}")
    check(not refused("Retro") and not refused("Dentist"), "events in a calendar aren't")
    r = s.post(f"{WEB}/calendar/invite", data={"invite": pl[0]["invite"], "answer": "DECLINED", "calendar": ""})
    check(r.ok and refused("Planning")[0]["refused"] == "declined", f"declined after ignoring: {r.text}")
    wait(lambda: "Declined: Planning" in gm_subjects("org", "INBOX"), "the organizer gets the decline")
    r = s.post(f"{WEB}/calendar/invite", data={"invite": pl[0]["invite"], "answer": "ACCEPTED", "calendar": "calendar"})
    check(r.ok and not refused("Planning"), f"accepted after all: {r.text}")
    check(planning() and planning()[0]["calendar"] == "calendar" and not planning()[0]["unanswered"], "back in the calendar picked, answered")
    wait(lambda: "Accepted: Planning" in gm_subjects("org", "INBOX"), "the organizer gets the answer")
    r = s.post(f"{WEB}/calendar/event/delete", data={"calendar": "calendar", "name": retro()[0]["name"]})
    check(r.ok and not retro() and refused("Retro") and refused("Retro")[0]["refused"] == "deleted", f"an accepted one deleted: {r.text}")
    # A weekly one ignored: every occurrence, from the invitation.
    g = gm_imap("test")
    g.append("INBOX", None, None, invite.replace(b"ignore-me@e2e", b"weekly@e2e").replace(b"Planning", b"Weekly")
             .replace(b"DTSTART:20991105T100000Z\r\nDTEND:20991105T110000Z", b"DTSTART:20991102T090000Z\r\nDTEND:20991102T093000Z\r\nRRULE:FREQ=WEEKLY;COUNT=10"))
    g.logout()
    weekly = lambda: [e for e in s.get(f"{WEB}/calendar/month/2099-11").json()["events"] if e["title"] == "Weekly" and not e.get("refused")]
    wait(lambda: len(weekly()) == 5, "a weekly invitation, five times in November")
    r = s.post(f"{WEB}/calendar/invite", data={"invite": weekly()[0]["invite"], "answer": "IGNORED", "calendar": ""})
    wk = refused("Weekly")
    check(r.ok and not weekly() and len(wk) == 5 and all(e["repeats"] and e["refused"] == "ignored" for e in wk), f"ignored: still five, flagged: {len(wk)}")
    # Another, begun long ago: it waits while it goes on, said with how it
    # repeats. One time of it moved by the organizer leaves the others.
    # (From someone else: who writes the most is checked below.)
    begun = (invite.replace(b"ignore-me@e2e", b"series@e2e").replace(b"Planning", b"Sprint").replace(b"From: Org <org@", b"From: Cal <cal@")
             .replace(b"DTSTART:20991105T100000Z\r\nDTEND:20991105T110000Z", b"DTSTART:20240102T090000Z\r\nDTEND:20240102T093000Z\r\nRRULE:FREQ=WEEKLY"))
    g = gm_imap("test")
    g.append("INBOX", None, None, begun)
    g.logout()
    waiting = lambda: s.get(f"{WEB}/invitations").text
    wait(lambda: "Sprint" in waiting(), "a weekly one begun in 2024 is waiting")
    check(re.search(r"Every week on Tuesday at 10:00</b> · next: <time", waiting()), "with how it repeats, and when next")
    sprint = lambda off=False: [e for e in s.get(f"{WEB}/calendar/month/2099-12").json()["events"] if e["title"] == "Sprint" and bool(e.get("refused")) == off]
    count = len(sprint())
    r = s.post(f"{WEB}/calendar/invite", data={"invite": sprint()[0]["invite"], "answer": "ACCEPTED", "calendar": "calendar"})
    check(r.ok and count >= 5 and len(sprint()) == count and not sprint()[0]["unanswered"], f"accepted: {count} times that month")
    g = gm_imap("test")
    g.append("INBOX", None, None, begun.replace(b"<series@e2e>", b"<moved@e2e>").replace(b"RRULE:FREQ=WEEKLY", b"SEQUENCE:1\r\nRECURRENCE-ID:20991208T090000Z")
             .replace(b"DTSTART:20240102T090000Z\r\nDTEND:20240102T093000Z", b"DTSTART:20991210T150000Z\r\nDTEND:20991210T153000Z"))
    g.logout()
    day = lambda d, h: int(datetime(2099, 12, d, h, tzinfo=timezone.utc).timestamp())
    starts = lambda off=False: {e["start"] for e in sprint(off)}
    wait(lambda: day(10, 15) in starts(), "one of them moved")
    check(len(sprint()) == count and day(8, 9) not in starts() and {day(1, 9), day(15, 9)} <= starts(), "the others stay")
    check("One time only of a repeating event" in waiting() and "its series is in Calendar" in waiting(), "asked about by itself")
    moved_inv = re.search(r'action="/invites/(\d+)"', waiting()).group(1)
    r = s.post(f"{WEB}/invites/{moved_inv}", data={"answer": "ACCEPTED", "calendar": ""})
    check(flash(r)[0] and len(sprint()) == count and all(e["calendar"] == "calendar" for e in sprint()) and "Nothing waiting" in waiting(), f"accepted, where its series is: {flash(r)}")
    # One time skipped: off the calendar and the agenda, back as it was.
    e = next(e for e in sprint() if e["start"] == day(10, 15))
    r = s.post(f"{WEB}/calendar/event/skip", data={"calendar": e["calendar"], "name": e["name"], "occurrence": e["occurrence"]})
    check(r.ok and day(10, 15) not in starts() and len(sprint()) == count - 1, f"one skipped: {r.text}")
    check([(x["start"], x["refused"]) for x in sprint(True)] == [(day(10, 15), "skipped")], "still in the feed, flagged")
    agenda = s.get(f"{WEB}/api/agenda", params={"from": "2099-12-10", "days": 1}).json()["events"]
    check(not [x for x in agenda if x["title"] == "Sprint"], "not in the agenda")
    r = s.post(f"{WEB}/calendar/event/skip", data={"calendar": e["calendar"], "name": e["name"], "occurrence": e["occurrence"], "back": "1"})
    check(r.ok and day(10, 15) in starts() and not sprint(True), f"put back: {r.text}")
    r = s.post(f"{WEB}/calendar/event/skip", data={"calendar": e["calendar"], "name": e["name"], "occurrence": day(11, 9)})
    check(r.status_code == 422 and "no such occurrence" in r.json()["error"], "a time it isn't on is refused")
    m.logout()

    # Open pages are told of changes, to fetch their list again.
    check(requests.get(f"{WEB}/mail/events", timeout=10).status_code == 401, "changes are told only when logged in")
    ev = s.get(f"{WEB}/mail/events", stream=True, timeout=10)
    check(ev.headers["content-type"].startswith("text/event-stream"), "as server-sent events")
    g = gm_imap("test")
    g.append("INBOX", None, None, message("told-live"))
    g.logout()
    told = next((l for l in ev.iter_lines(chunk_size=1, decode_unicode=True) if l == "event: changed"), None)
    ev.close()
    check(told, "mail come in is told")

    filters(s, inbox)
    if len(sys.argv) > 1:
        from cdp import CHROME
        if os.access(CHROME, os.X_OK):
            filter_menu(s, inbox, sys.argv[1])
            invitation_filters(sys.argv[1])
        else:
            print("(no Chrome: the Filter menu's browser checks skipped)")
    all_mail(s, inbox)
    keeping(s, inbox)
    storage(s)
    retiring(s, inbox)
    # After storage (Settings shows what's used, worked out at most every minute).
    search_delay(s, inbox)
    mail_rules(s, inbox)
    told = answered_in_an_app(s)
    unticked_attachments(s, sys.argv[1] if len(sys.argv) > 1 else None)
    writing(s, sys.argv[1] if len(sys.argv) > 1 else None)
    told()
    if len(sys.argv) > 1 and os.access(__import__("cdp").CHROME, os.X_OK):
        scrolling(s, sys.argv[1])
        phone_reading(s, sys.argv[1])


def all_mail(s, inbox):
    """All mail: every folder's mail, once; Spam and Trash told, and hidden on
    demand; Not spam; no unread count; nothing moved into it."""
    every = node_id(s, "All mail")
    check(every, "the tree has All mail")
    side = s.get(f"{WEB}/box/{inbox}").text
    link = re.search(rf'<a class="folder[^"]*" href="/box/{every}"[^>]*>(.*?)</a>', side, re.S).group(1)
    check('class="badge"' in side and 'class="badge"' not in link, "no unread count on All mail (the inbox has one)")

    def listed(**p):
        """{subject: its row's HTML} of All mail."""
        page = s.get(f"{WEB}/box/{every}", params=p).text
        found = (re.search(r'<span class="subject">([^<]*)</span>', c) for c in page.split('<div class="row')[1:])
        return {html.unescape(f.group(1)): f.string for f in found if f}

    rows_ = listed()
    check({"hello-1", "spam-test", "bulk-0", "bulk-2", "org-hello", "ahead"} <= set(rows_), f"every folder's mail, both accounts': {sorted(rows_)}")
    check('<span class="tag bin">Spam</span>' in rows_["hello-1"] and '<span class="tag bin">Trash</span>' in rows_["spam-test"], "Spam and Trash told on their rows")
    check('class="tag bin"' not in rows_["bulk-0"] and '<span class="tag">Test</span>' in rows_["bulk-0"], "the others have their account only")
    hidden = listed(hide="1")
    check("hello-1" not in hidden and "spam-test" not in hidden and "bulk-0" in hidden, "Hide Spam and Trash")
    page = s.get(f"{WEB}/box/{every}", params={"hide": "1"}).text
    check("Without Spam and Trash" in page and 'name="hide" value="1" checked' in page, "with its chip, ticked in the menu")
    check('name="hide"' not in s.get(f"{WEB}/box/{inbox}").text, "offered in All mail only")
    check(set(listed(q="spam-test")) == {"spam-test"}, "the search goes through everything, the Trash too")

    # A message in two folders of an account shows once.
    twice = message("twice")
    g = gm_imap("test")
    g.append("INBOX", None, None, twice)
    g.append("Projects", None, None, twice)
    g.logout()
    r = s.post(f"{WEB}/mail/refresh", params={"folder": every})
    check(r.ok and r.json()["done"], f"Refresh from All mail goes through every folder: {r.text}")
    check("twice" in rows(s, inbox) and "twice" in rows(s, node_id(s, "Projects")), "in Test's inbox and Projects")
    check(s.get(f"{WEB}/box/{every}").text.count('<span class="subject">twice</span>') == 1, "once in All mail")
    check('class="tag bin"' not in listed()["twice"], "its inbox copy")

    ids = rows(s, every)
    view = s.get(f"{WEB}/msg/{ids['hello-1']}").text
    check('value="notspam"' in view and 'value="notspam"' not in s.get(f"{WEB}/msg/{ids['bulk-0']}").text, "Not spam, for a message in Spam only")
    menu = view.split('name="to"')[1].split("</select>")[0]
    check(f'value="{every}"' not in menu, "Move to… doesn't offer All mail")
    check("Delete this message for good?" in s.get(f"{WEB}/msg/{ids['spam-test']}").text and "for good?" not in view, "deleting from the Trash asks first")
    r = s.post(f"{WEB}/msg/{ids['bulk-0']}", data={"action": "move", "to": str(every), "back": str(every)})
    check(flash(r)[1] == "All mail shows the mail of every folder: put it in one of them", f"nothing moves into it: {flash(r)}")

    listed_at = f"/box/{every}?page=0"
    bulk = lambda action, *subjects_: s.post(f"{WEB}/box/{every}/bulk", data=[("back", listed_at), ("action", action)] + [("id", str(ids[x])) for x in subjects_])
    check(flash(bulk("notspam", "bulk-0"))[1] == "None of them is in Spam.", "Not spam on mail out of Spam: said so")
    check(flash(bulk("notspam", "hello-1", "bulk-0"))[0] == "Moved 1 message to the inbox.", "Not spam from All mail")
    wait(lambda: "hello-1" in gm_subjects("test", "INBOX") and "hello-1" not in gm_subjects("test", "Spam"), "back in Test's inbox at GreenMail")
    check("hello-1" in rows(s, inbox) and 'class="tag bin"' not in listed()["hello-1"], "in the inbox; no longer told Spam")
    check(flash(bulk("delete", "spam-test"))[0] == "Deleted 1 message.", "deleted from All mail, out of the Trash: for good")
    wait(lambda: "spam-test" not in gm_subjects("test", "Trash"), "gone from Test's Trash at GreenMail")
    check("spam-test" not in listed(), "and from All mail")


def keeping(s, inbox):
    """What an account keeps: its older mail is fetched; attachments, then
    mail, from before a date are removed once confirmed, and fetched again
    when the date goes."""
    import base64
    pdf = os.urandom(30000)
    old = (
        b"From: a@b.c\r\nTo: test@local.test\r\nSubject: keep-old\r\nMessage-ID: <keep-old@e2e>\r\nMIME-Version: 1.0\r\n"
        b"Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nold text\r\n"
        # Sent as octet-stream, as some senders do: downloaded as a PDF all the same.
        b"--b\r\nContent-Type: application/octet-stream; name=old.pdf\r\nContent-Disposition: attachment; filename=old.pdf\r\n"
        b"Content-Transfer-Encoding: base64\r\n\r\n" + base64.encodebytes(pdf).replace(b"\n", b"\r\n") + b"--b--\r\n"
    )
    g = gm_imap("test")
    g.append("INBOX", None, imaplib.Time2Internaldate(datetime(2015, 3, 1, 10, tzinfo=timezone.utc)), old)
    g.logout()
    s.post(f"{WEB}/mail/refresh")
    wait(lambda: "keep-old" in rows(s, inbox), "mail from 2015 comes in")
    view = lambda: s.get(f"{WEB}/msg/{rows(s, inbox)['keep-old']}").text
    att = lambda: re.search(r'href="(/msg/\d+/att/\d+)">📎 old.pdf', view())
    check(att() and s.get(f"{WEB}{att().group(1)}").content == pdf, "with its attachment")
    r = s.get(f"{WEB}{att().group(1)}")
    check(r.headers["Content-Type"] == "application/pdf" and r.headers["Content-Disposition"].startswith('attachment; filename="old.pdf"'),
          f"downloaded as a PDF, under its name, though sent as octet-stream: {r.headers}")
    check('action="/mail/accounts/test/keep"' in s.get(f"{WEB}/mail/accounts/test").text, "the account's page says what it keeps")
    check(re.search(r"\d+ messages kept here \(\d+ (KB|MB)\)", s.get(f"{WEB}/mail/status").json()["test"]), "and the Mail page what it takes")

    keep = lambda **f: s.post(f"{WEB}/mail/accounts/test/keep", data={"mail_since": "", "attachments_since": "", **f})
    r = keep(attachments_since="2016-01-01")
    check("Remove from valet?" in r.text and "<b>1 attachment</b> of 1 message from before 2016-01-01" in r.text and re.search(r"freeing about <b>3\d KB</b>", r.text),
          f"attachments from before a date: what goes is said first {r.text[-1500:]}")
    check("2016-01-01" not in s.get(f"{WEB}/mail/accounts/test").text, "nothing saved yet")
    r = keep(attachments_since="2016-01-01", confirm="1")
    check(flash(r)[0] == "Saved what Test keeps: what it no longer keeps is being removed.", f"confirmed: {flash(r)}")
    wait(lambda: "old.pdf" in view() and ", not kept" in view() and not att(), "the attachment is gone, its name stays")
    check("old text" in view(), "the text stays")
    check("attachments since 2016-01-01" in s.get(f"{WEB}/mail/status").json()["test"], "the Mail page says so")
    r = keep(attachments_since="2016-01-01")
    check("Remove from valet?" not in r.text and flash(r)[0] == "Saved what Test keeps.", "nothing more to remove: saved without asking")

    r = keep()
    check(flash(r)[0] == "Saved what Test keeps: what's missing is being fetched (see its status below).", f"all attachments again: {flash(r)}")
    wait(lambda: att() and s.get(f"{WEB}{att().group(1)}").content == pdf, "the attachment is fetched again, whole")

    r = keep(mail_since="2016-01-01")
    check("<b>1 message</b> from before 2016-01-01 will be removed from valet" in r.text, "mail from before a date: said first")
    keep(mail_since="2016-01-01", confirm="1")
    wait(lambda: "keep-old" not in rows(s, inbox), "it leaves valet")
    check("keep-old" in gm_subjects("test", "INBOX"), "not the provider")
    check("filt-old" in rows(s, inbox), "mail since then stays")
    keep()
    wait(lambda: "keep-old" in rows(s, inbox), "all the mail again: it comes back")
    check(att() and s.get(f"{WEB}{att().group(1)}").content == pdf, "whole")
    check(flash(keep(mail_since="2016-13-45"))[1] == "2016-13-45 isn't a date.", "a wrong date is refused")


def storage(s):
    """What valet's data takes, in all and by account; the alert by email."""
    over = s.get(f"{WEB}/settings").text
    check(re.search(r"[\d.]+ (KB|MB)<small> used by valet", over) and 'href="/storage"' in over, "the Overview says what valet's data takes")
    check(re.search(r'<li><i style="background:var\(--s1\)"></i>Test <b>', over) and "Calendars, indexes and other" in over, "a bar by account, and the rest")
    page = s.get(f"{WEB}/storage").text
    check(page.count('<div class="card viz">') == 3, "Storage: the whole, then each account")
    test = page[page.index("Test <span"):]
    check(all(k in test for k in ("Text and formatting", "Attachments", "Spam and Trash")) and re.search(r"\d+ messages, \d+ attachments", test),
          "each account by kind, with its counts")
    # Worked out once a minute at most: the attachment fetched again just before may not be in it yet.
    segment = r'<span style="flex:\d+ 1 0; background:var\(--s2\)" title="Attachments: '
    account = lambda: (lambda p: p[p.index("Test <span"):])(s.get(f"{WEB}/storage").text)
    wait(lambda: re.search(segment, account()), "its attachments are a segment, told on hover", 70)

    r = s.post(f"{WEB}/storage", data={"gb": "lots", "account": "test"})
    check(flash(r)[1] == "lots isn't a size in GB.", "a size that isn't one is refused")
    r = s.post(f"{WEB}/storage", data={"gb": "0.0001", "account": "test"})
    check(flash(r)[0] == "Saved: an email when valet's data nears 100 KB." and "the alert is at 100 KB" in r.text and "Near the alert's size" in r.text,
          "an alert far below what's used: saved, and the page says it's near")
    wait(lambda: any(t.startswith("valet's data takes") for t in gm_subjects("test", "INBOX")), "the alert is emailed to the account's address")
    r = s.post(f"{WEB}/storage/test")
    check(flash(r)[0] == "Test sent to test@local.test.", "Send a test")
    wait(lambda: any(t.startswith("Test: valet's data takes") for t in gm_subjects("test", "INBOX")), "the test arrives")
    r = s.post(f"{WEB}/storage", data={"gb": "", "account": "test"})
    check(flash(r)[0] == "No storage alert." and "the alert is at" not in r.text, "no alert")


def retiring(s, inbox):
    """An account out of service: its sync stops, its mail stays, changes stay in valet; then syncing again."""
    r = s.post(f"{WEB}/mail/accounts/org/retire", data={"action": "retire"})
    check(flash(r)[0] == "Org no longer syncs: its mail stays here.", "stop syncing Org, keep the mail")
    card = re.search(r'<div class="card retired">.*?</div>\s*</div>', r.text, re.S)
    check(card and "Org" in card.group(0) and "Retired" in card.group(0) and "Sync again" in card.group(0), "its card says so, with Sync again")
    status = s.get(f"{WEB}/mail/status").json()["org"]
    check("Not synced since" in status and "●" not in status, f"no error shown for it: {status}")
    check("org-hello" in rows(s, inbox), "its mail is still in the combined inbox")

    g = gm_imap("org")
    g.append("INBOX", None, None, message("org-after", to="org@local.test"))
    g.logout()
    r = s.post(f"{WEB}/mail/refresh")
    check(r.ok and r.json() == {"done": True, "failed": [], "waiting": []}, f"Refresh leaves it out, no failure: {r.text}")
    time.sleep(2)
    check("org-after" not in rows(s, inbox), "nothing new is fetched")

    hello = rows(s, inbox)["org-hello"]
    r = s.post(f"{WEB}/msg/{hello}", data={"action": "flag", "back": str(inbox)})
    check("★ Unflag" in r.text, "flagging its mail works here")
    time.sleep(2)
    g = gm_imap("org")
    g.select("INBOX")
    flagged = g.search(None, '(FLAGGED SUBJECT "org-hello")')[1][0]
    g.logout()
    check(flagged == b"", "and stays in valet: not flagged at the provider")
    s.post(f"{WEB}/tree", data={"name": "Only-new", "parent": ""})
    r = s.post(f"{WEB}/msg/{hello}", data={"action": "move", "to": str(node_id(s, "Only-new")), "back": str(inbox)})
    check("Org is retired: its folders no longer change at the provider" in (flash(r)[1] or ""), f"no folder is made for it: {flash(r)}")

    page = s.get(f"{WEB}/compose").text
    check('<option value="org@local.test"' not in page and '<option value="test@local.test"' in page, "it isn't offered to send from")
    r = s.post(f"{WEB}/compose", files={"from": (None, "org@local.test"), "to": (None, "x@y.z"), "subject": (None, "nope"), "html": (None, "<div>hi</div>")})
    check("Not sent: pick an address to send from" in r.text, "nor does it send")
    reply = s.get(f"{WEB}/compose", params={"reply": hello}).text
    check('<option value="test@local.test" selected' in reply or 'selected' not in reply.split('name="from"')[1].split("</select>")[0], "a reply to its mail goes from a live account")

    r = s.post(f"{WEB}/mail/accounts/org/retire", data={"action": "resume"})
    check(flash(r)[0] == "Syncing Org again." and '<div class="card retired">' not in r.text, "Sync again")
    wait(lambda: "org-after" in rows(s, inbox), "what came meanwhile is fetched")


def filters(s, inbox):
    """The list's filters, alone and together, and the people suggested."""
    att = (
        "From: =?utf-8?q?Zo=C3=A9_Martin?= <zoe@acme.test>\r\nTo: test@local.test\r\nCc: Bob <bob@acme.test>\r\n"
        f"Subject: filt-att\r\nDate: {email.utils.formatdate()}\r\nMIME-Version: 1.0\r\n"
        "Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nthe report\r\n"
        "--b\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=r.pdf\r\n\r\n%PDF-1\r\n--b--\r\n"
    ).encode()
    old = re.sub(rb"Date: [^\r]*", b"Date: Wed, 15 Jan 2020 10:00:00 +0000", message("filt-old"))
    g = gm_imap("test")
    g.append("INBOX", r"(\Flagged)", None, att)
    g.append("INBOX", None, imaplib.Time2Internaldate(datetime(2020, 1, 15, 10, tzinfo=timezone.utc)), old)
    g.logout()
    wait(lambda: {"filt-att", "filt-old"} <= set(rows(s, inbox)), "two messages to filter come in")
    page = lambda **p: s.get(f"{WEB}/box/{inbox}", params=p).text
    listed = lambda **p: {html.unescape(t) for t in re.findall(r'<span class="subject">([^<]*)</span>', page(**p))}
    everything = listed()

    check(listed(**{"from": "ZOÉ"}) == {"filt-att"} and listed(**{"from": "acme.test"}) == {"filt-att"}, "From: part of the sender's name or address")
    check(listed(to="bob") == {"filt-att"}, "To: Cc counts")
    # The search: words by their start, all of them, accents and case aside.
    check(listed(q="REPO") == {"filt-att"} and listed(q="the rep") == {"filt-att"}, "a word's start; every word")
    check(listed(q="zoe") == {"filt-att"} and listed(q="zoé@acme") == {"filt-att"}, "a sender's name, accents aside; an address")
    check(not listed(q="eport") and not listed(q="report zzz"), "not the middle of a word; nothing without every word")
    with_files = listed(attachment="1")
    check("filt-att" in with_files and "filt-old" not in with_files and "Invitation: Planning" not in with_files, f"with attachments (an invitation's .ics isn't one): {with_files}")
    check(listed(invite="1") == {"Invitation: Planning", "Invitation: Retro", "Invitation: Standup", "Invitation: Weekly", "Invitation: Sprint"}, "invitations, not the answer to one")
    starred = listed(starred="1")
    check("filt-att" in starred and "filt-old" not in starred, "starred only")
    check("ahead" in listed(read="read") and "ahead" not in listed(read="unread") and "filt-att" in listed(read="unread"), "read, unread")
    check(listed(when="custom", since="2020-01-31", until="2020-01-01") == {"filt-old"}, "between two dates (either order)")
    check("filt-old" not in listed(when="week") and "filt-att" in listed(when="today"), "the last days")
    check(listed(when="", since="2020-01-01", until="2020-01-31") == everything, "dates count only for Between dates")
    check(listed(read="unread", attachment="1", **{"from": "zoe"}) == {"filt-att"}, "filters together")
    check(listed(q="report", starred="1") == {"filt-att"} and "No message matches." in page(q="report", read="read"), "and with the search")

    on = page(read="unread", **{"from": "zoe"})
    check('<span class="count" aria-label="2 on">2</span>' in on, "the Filter button counts the filters on")
    chips = dict((html.unescape(t), html.unescape(h)) for h, t in re.findall(r'<a class="chip" href="([^"]*)"[^>]*>([^<]*)<', on))
    check(chips == {"Unread": f"/box/{inbox}?page=0&from=zoe", "From: zoe": f"/box/{inbox}?page=0&read=unread"}, f"a chip each, which removes it: {chips}")
    check(f'href="/box/{inbox}?page=0"' in on and "Clear filters" in on, "and Clear filters")
    check('<input type="radio" name="read" value="unread" checked>' in on and 'name="from" value="zoe"' in on, "the menu shows what is on")

    sug = lambda field, q: s.get(f"{WEB}/box/{inbox}/addresses", params={"field": field, "q": q}).json()
    check(sug("from", "zo")[:1] == [{"name": "Zoé Martin", "address": "zoe@acme.test"}], f"senders suggested as typed: {sug('from', 'zo')}")
    check(sug("to", "bo")[:1] == [{"name": "Bob", "address": "bob@acme.test"}] and not sug("from", "bob@"), "recipients for To")
    check(sug("from", "")[0]["address"] == "someone@else.org", "nothing typed: the most frequent first")
    check(requests.get(f"{WEB}/box/{inbox}/addresses?q=zo", timeout=10).status_code == 401, "suggestions only when logged in")


def invitation_filters(out):
    """The Invitations page's Filter menu in Chrome: not answered and upcoming
    at first, each choice applied in place."""
    from cdp import Browser
    shots = os.path.join(out, "shots")
    os.makedirs(shots, exist_ok=True)
    b = Browser(os.path.join(out, "chrome-invites"), port=9336)
    b.go(f"{WEB}/login")
    b.js(f"document.querySelector('input[name=password]').value = {os.environ['VALET_PASSWORD']!r}; document.querySelector('form').submit()")
    b.settle(1.5)
    b.go(f"{WEB}/invitations", 1.5)

    def until(expr, what):
        end = time.time() + 10
        while time.time() < end and not b.js(expr):
            b.settle(0.2)
        check(b.js(expr), what)

    # Each card's title (a repeating one also says when, in bold).
    cards = "JSON.stringify([...document.querySelectorAll('.card')].map(c => c.querySelector('b:first-child')?.textContent).filter(Boolean).sort())"
    every = '["Planning","Planning","Retro","Sprint","Sprint","Standup","Weekly"]'
    check(b.js(cards) == "[]" and b.js("document.querySelector('details.filter > summary .count')?.textContent") == "2", "both answered: none shown, two filters on")
    check(b.js("[...document.querySelectorAll('.filters-on a.chip')].map(a => a.firstChild.textContent).join()") == "Not answered,Upcoming", "said on chips")
    b.js("document.querySelector('details.filter > summary').click()")
    check(b.js("document.querySelector('.filter .panel').checkVisibility() && getComputedStyle(document.querySelector('.filter .panel')).position === 'absolute'"), "Filter opens its menu, styled as the mail's")
    b.js("window.samePage = true")
    b.js("document.querySelector('input[name=status][value=all]').click()")
    # Planning and Sprint twice: each and its update (each version is a card).
    until(f"location.search === '?status=all' && {cards} === '{every}'", "All applies at once")
    check(b.js("window.samePage && document.querySelector('details.filter').open"), "in place, the menu still open")
    b.js("{ const i = document.querySelector('input[name=q]'); i.focus(); i.value = 'retro'; i.dispatchEvent(new Event('input', { bubbles: true })) }")
    until(f"location.search === '?q=retro&status=all' && {cards} === '[\"Retro\"]' && !document.querySelector('[data-swap=clear-search]').hidden",
          "the search applies as it's typed, no other filter changed")
    b.js("{ const i = document.querySelector('input[name=q]'); i.value = ''; i.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })) }")
    until(f"location.search === '?status=all' && {cards} === '{every}'", "emptied, with Enter: at once")
    check(b.js("window.samePage === true"), "still in place")
    check(b.js("document.querySelector('form[action^=\"/invites/\"] input[name=back]').value") == "/invitations?status=all", "an answer comes back here")
    b.js("{ const i = document.getElementById('filter-from'); i.focus(); i.value = 'nobody'; i.dispatchEvent(new Event('input', { bubbles: true })) }")
    until(f"{cards} === '[]' && document.body.textContent.includes('No invitation matches')", "an organizer typed applies after a pause")
    b.shot(f"{shots}/invitations-filter.png")
    b.js("document.querySelector('[data-swap=filter-reset]').click()")
    b.settle(1.5)
    check(b.js("location.search") == "" and b.js(cards) == "[]", "Reset: back to those waiting")
    check(not b.errors, f"no script errors: {b.errors}")
    b.close()


def scrolling(s, out):
    """A long list grows as it is scrolled, 50 rows at a time, and its
    address says how far: reopening it, or closing a message read from it,
    shows as many; changes swap them all in."""
    from cdp import Browser
    projects = node_id(s, "Projects")
    total = lambda: int(re.search(r"of (\d+)</span>", s.get(f"{WEB}/box/{projects}").text).group(1))
    g = gm_imap("test")
    for i in range(120):
        g.append("Projects", None, imaplib.Time2Internaldate(time.time() - 86400 * (i + 1)), message(f"long-{i:03}"))
    g.logout()
    s.post(f"{WEB}/mail/refresh", params={"folder": projects})
    wait(lambda: total() >= 122, "120 more in Projects")
    n = total()
    b = Browser(os.path.join(out, "chrome-scroll"), port=9337)
    try:
        b.go(f"{WEB}/login")
        b.js(f"document.querySelector('input[name=password]').value = {os.environ['VALET_PASSWORD']!r}; document.querySelector('form').submit()")
        b.settle(1.5)
        # A short window: the first 50 rows don't reach its end.
        b.call("Emulation.setDeviceMetricsOverride", width=1280, height=700, deviceScaleFactor=1, mobile=False)
        b.go(f"{WEB}/box/{projects}", 2)
        count = lambda: b.js("document.querySelectorAll('#bulk .list .row').length")
        check(count() == 50 and b.js("location.search") == "", "50 rows at first")
        b.js("window.samePage = true")

        def scroll_to_end():
            b.js("for (let e = document.querySelector('.pager'); e; e = e.parentElement) e.scrollTop = e.scrollHeight; scrollTo(0, document.body.scrollHeight)")
            b.settle(1)

        scroll_to_end()
        check(count() == 100 and b.js("location.search") == "?page=0&n=100", f"scrolled down: 50 more, said in the address ({count()}, {b.js('location.search')})")
        scroll_to_end()
        ids = b.js("[...document.querySelectorAll('#bulk .list a.link')].map(a => a.dataset.id)")
        check(len(ids) == n and len(set(ids)) == n, f"to the end: every message once ({len(ids)} of {n})")
        check(b.js("!document.querySelector('.pager[data-more]') && !document.querySelector('.pager a')"), "nothing more, no Older link")
        check(b.js("document.querySelector('.pager span:nth-child(2)').textContent") == f"1–{n} of {n}", "the pager counts them all")
        check(b.js("window.samePage === true"), "in place")
        b.js("document.querySelectorAll('#bulk .list a.link')[110].click()")
        b.settle(1.5)
        check(b.js("!!document.querySelector('.readcol') && location.search.startsWith('?page=0&n=150&open=')"), "a message far down opens beside the list")
        b.js("document.querySelector('.list .row.open a.link').click()")
        b.settle(1)
        check(b.js("location.search") == "?page=0&n=150" and count() == n, "closed: the whole list still there")
        g = gm_imap("test")
        g.append("Projects", None, None, message("long-new"))
        g.logout()
        s.post(f"{WEB}/mail/refresh", params={"folder": projects})
        end = time.time() + 15
        while time.time() < end and count() != n + 1:
            b.settle(0.5)
        check(count() == n + 1 and b.js("document.querySelector('#bulk .list .subject').textContent") == "long-new", "new mail swaps every row in, the new one on top")
        b.go(f"{WEB}/box/{projects}?page=0&n=150", 2)
        check(count() == n + 1, "reopened from its address: as many rows")
        check(not b.errors, f"no script errors: {b.errors}")
    finally:
        b.close()


def phone_reading(s, out):
    """On a phone, a message takes the whole screen: a bar to go back, one
    with the usual actions (the others under More). On its way, its subject
    shows over a spinner; slow, the page opens it instead. Back finds the
    list scrolled as it was. The first unread ones are fetched ahead."""
    from cdp import Browser
    projects = node_id(s, "Projects")
    b = Browser(os.path.join(out, "chrome-phone"), width=390, height=844, port=9338, mobile=True)
    shown = lambda sel: b.js(f"[...document.querySelectorAll({sel!r})].filter(e => e.checkVisibility()).map(e => e.textContent.trim())")
    try:
        b.go(f"{WEB}/login")
        b.js(f"document.querySelector('input[name=password]').value = {os.environ['VALET_PASSWORD']!r}; document.querySelector('form').submit()")
        b.settle(1.5)
        b.go(f"{WEB}/box/{projects}", 3)
        unread = b.js("document.querySelectorAll('#bulk .list .row.unread').length")
        ahead = b.js("performance.getEntriesByType('resource').filter(e => e.name.includes('fragment=1')).length")
        check(ahead == min(3, unread), f"the first unread ones fetched ahead ({ahead} of {unread} unread)")
        check(shown(".compose-fab") == ["Write"], "Write floats over the list")
        b.js("scrollTo(0, 600)")
        y = b.js("scrollY")
        b.js("document.querySelectorAll('#bulk .list a.link')[8].click()")
        b.settle(1.5)
        check(b.js("!!document.querySelector('.readcol:not(.pending) .reader') && new URLSearchParams(location.search).has('open')"), "a message opens")
        check(not b.js("document.querySelector('body > header').checkVisibility() || document.querySelector('.listcol').checkVisibility()"), "alone: no site bar, no list")
        check(b.js("scrollY") == 0, "from its top")
        check(shown(".msg-top a") == ["✕ Close"] and b.js("document.querySelector('.msg-top span').checkVisibility()") is False, "a bar to go back, an arrow only")
        check(shown(".msg-actions > *") == ["Reply", "Archive", "Delete", "More"], f"the usual actions at the bottom: {shown('.msg-actions > *')}")
        check(shown(".more-panel > *") == [], "the others hidden")
        b.js("document.querySelector('.more-toggle').click()")
        more = shown(".more-panel > *")
        check(len(more) == 5 and more[:2] == ["Reply all", "Forward"] and more[3] == "Mark unread" and more[4].startswith("Move to…"), f"More shows the others: {more[:4]}")
        b.js("document.querySelector('.readcol .headers').click()")
        check(shown(".more-panel > *") == [], "a tap elsewhere hides them")
        b.js("history.back()")
        b.settle(1)
        check(b.js("!document.querySelector('.readcol') && !new URLSearchParams(location.search).has('open')"), "Back: the list again")
        check(b.js("scrollY") == y and b.js("document.querySelector('body > header').checkVisibility()"), f"scrolled as it was ({b.js('scrollY')} for {y}), the site bar back")
        # valet slow to answer: the fragment never comes.
        b.js("const f = window.fetch; window.fetch = (u, o) => String(u).includes('fragment=1') ? new Promise(() => {}) : f(u, o); window.samePage = 1")
        subject = b.js("document.querySelector('#bulk .list .row:not(.unread) .subject').textContent")
        b.js("document.querySelector('#bulk .list .row:not(.unread) a.link').click()")
        b.settle(0.5)
        check(b.js("!!document.querySelector('.readcol.pending .spin')") and b.js("document.querySelector('.readcol h1').textContent") == subject, "on its way: its subject, a spinner")
        b.settle(7)
        check(b.js("window.samePage === undefined && !!document.querySelector('.readcol .reader iframe, .readcol .reader pre')"), "too slow: the page opens it")
        check(not b.errors, f"no script errors: {b.errors}")
    finally:
        b.close()


def mail_rules(s, inbox):
    """New inbox mail from a sender goes to a folder, at the provider too, in each account; no notification."""
    badge = lambda: s.get(f"{WEB}/mail/badge.json").json()["badge"]
    def arrive(user, subject, frm):
        g = gm_imap(user)
        g.append("INBOX", None, None, message(subject, frm=frm, to=f"{user}@local.test"))
        g.logout()
        check(s.post(f"{WEB}/mail/refresh").ok, f"{subject} arrives")

    s.post(f"{WEB}/tree", data={"name": "Newsletters", "parent": ""})
    news, spam = node_id(s, "Newsletters"), node_id(s, "Spam")
    check('href="/rules"' in s.get(f"{WEB}/settings").text and "No rule yet." in s.get(f"{WEB}/rules").text, "Settings leads to the rules, none yet")
    for sender, node in (("acme", news), ("a@b.c, d@e.f", news), ("a@b.c", inbox), ("a@b.c", node_id(s, "All mail"))):
        check(flash(s.post(f"{WEB}/rules", data={"sender": sender, "node": str(node)}))[1], f"{sender!r} into {node} refused")
    check(flash(s.post(f"{WEB}/rules", data={"sender": "a@b.c", "node": ""}))[1] == "choose a folder", "a rule needs a folder")

    for sender, node in (("@news.test", news), ("Zoe <ZOE@news.test>", spam), ("someone@else.org", news)):
        check(flash(s.post(f"{WEB}/rules", data={"sender": sender, "node": str(node)}))[0] == "Rule added.", f"rule for {sender}")
    check(flash(s.post(f"{WEB}/rules", data={"sender": "@NEWS.test", "node": str(spam)}))[1] == "@news.test has a rule already", "one rule per sender")
    rule = lambda sender: re.search(rf'action="/rules/(\d+)"[^>]*>\s*<input name="sender" value="{re.escape(sender)}"', s.get(f"{WEB}/rules").text).group(1)

    # Mail already there stays, though someone@else.org has a rule now.
    before, known = badge(), rows(s, inbox)
    check(s.post(f"{WEB}/mail/refresh").ok and rows(s, inbox) == known, "mail already in the inbox stays")
    s.post(f"{WEB}/rules/{rule('someone@else.org')}/delete")

    arrive("test", "rule-domain", "Acme <hi@mail.news.test>")
    wait(lambda: "rule-domain" in gm_subjects("test", "Newsletters"), "a subdomain's mail is in the folder, made at the provider")
    check("rule-domain" not in gm_subjects("test", "INBOX"), "and out of the provider's inbox")
    wait(lambda: "rule-domain" in rows(s, news) and "rule-domain" not in rows(s, inbox), "valet shows it there")
    arrive("org", "rule-org", "hi@news.test")
    wait(lambda: "rule-org" in gm_subjects("org", "Newsletters"), "a rule covers every account: the folder is made in Org too")
    arrive("test", "rule-zoe", "zoe@news.test")
    wait(lambda: "rule-zoe" in gm_subjects("test", "Spam"), "an address's rule before its domain's")
    check(badge() == before, "filed mail doesn't count on the badge")
    arrive("test", "rule-none", "other@elsewhere.test")
    wait(lambda: "rule-none" in rows(s, inbox), "other mail stays in the inbox")
    check(badge() == before + 1 and "rule-none" in gm_subjects("test", "INBOX"), "and counts")

    # Moved back from valet, it stays.
    r = s.post(f"{WEB}/msg/{rows(s, news)['rule-domain']}", data={"action": "move", "to": str(inbox), "back": str(news)})
    check(flash(r)[0] == "Moved.", "move it back to the inbox")
    wait(lambda: "rule-domain" in gm_subjects("test", "INBOX"), "it is back at the provider")
    s.post(f"{WEB}/mail/refresh")
    s.post(f"{WEB}/mail/refresh")
    check("rule-domain" in rows(s, inbox) and "rule-domain" in gm_subjects("test", "INBOX"), "the rule leaves it there")

    # Its folder deleted, a rule waits for another.
    s.post(f"{WEB}/tree/{news}", data={"action": "delete"})
    check("Its folder was deleted: choose another" in s.get(f"{WEB}/rules").text, "a rule without its folder says so")
    arrive("test", "rule-waiting", "hi@news.test")
    wait(lambda: "rule-waiting" in rows(s, inbox), "its mail stays in the inbox")
    check("rule-waiting" in gm_subjects("test", "INBOX"), "at the provider too")
    r = s.post(f"{WEB}/rules/{rule('@news.test')}", data={"sender": "@news.test", "node": str(spam)})
    check(flash(r)[0] == "Saved." and "Its folder was deleted" not in r.text, "another folder chosen")
    arrive("test", "rule-again", "hi@news.test")
    wait(lambda: "rule-again" in gm_subjects("test", "Spam"), "it files again")
    for sender in ("@news.test", "zoe@news.test"):
        check(flash(s.post(f"{WEB}/rules/{rule(sender)}/delete"))[0] == "Deleted.", f"{sender}'s rule deleted")
    arrive("test", "rule-gone", "hi@news.test")
    wait(lambda: "rule-gone" in rows(s, inbox), "without a rule, mail stays in the inbox")

    # From a message.
    s.post(f"{WEB}/tree", data={"name": "Bosses", "parent": ""})
    bosses = node_id(s, "Bosses")
    made = lambda id, **f: s.post(f"{WEB}/msg/{id}", data={"action": "rule", "back": str(inbox), **f})
    senders = lambda page: re.findall(r'<option value="([^"]+)">\1</option>', page.split('name="sender"')[1].split("</select>")[0]) if 'name="sender"' in page else []
    arrive("test", "from-boss", "Boss <Boss@corp.test>")
    boss = wait(lambda: rows(s, inbox).get("from-boss"), "a message to make a rule from")
    page = s.get(f"{WEB}/msg/{boss}").text
    check("Make a rule…" in page and senders(page) == ["boss@corp.test", "@corp.test"], f"it offers its address, then its domain: {senders(page)}")
    check(flash(made(boss, sender="boss@corp.test"))[1] == "choose a folder", "a rule from a message needs a folder too")
    check(flash(made(boss, sender="boss@corp.test", node=str(bosses), also="1"))[0] == "Rule added, and this message moved.", "rule made, message moved")
    wait(lambda: "from-boss" in gm_subjects("test", "Bosses"), "it moved at the provider, its folder made")
    check("from-boss" not in rows(s, inbox), "and left the inbox")
    arrive("test", "from-boss-2", "boss@corp.test")
    wait(lambda: "from-boss-2" in gm_subjects("test", "Bosses"), "the sender's next mail follows")
    moved = wait(lambda: rows(s, bosses).get("from-boss"), "it is in the folder")
    page = s.get(f"{WEB}/msg/{moved}").text
    check("Mail from boss@corp.test goes to Bosses" in page and 'href="/rules"' in page and "Make a rule…" not in page, "its message says so, with Edit, and offers no other")
    check(flash(made(moved, sender="boss@corp.test", node=str(bosses)))[1] == "boss@corp.test has a rule already", "one rule per sender, there too")

    arrive("test", "from-corp", "ann@corp.test")
    ann = wait(lambda: rows(s, inbox).get("from-corp"), "another sender of that domain")
    check(flash(made(ann, sender="@corp.test", node=str(bosses)))[0] == "Rule added.", "unticked: the rule alone")
    check("from-corp" in rows(s, inbox), "the message stays")
    page = s.get(f"{WEB}/msg/{ann}").text
    check("Mail from @corp.test goes to Bosses" in page and senders(page) == ["ann@corp.test"], f"its domain's rule shown, its address still free: {senders(page)}")
    arrive("test", "from-me", "test@local.test")
    mine = wait(lambda: rows(s, inbox).get("from-me"), "a message from one of my addresses")
    check("Make a rule…" not in s.get(f"{WEB}/msg/{mine}").text, "offers no rule")
    for sender in ("boss@corp.test", "@corp.test"):
        s.post(f"{WEB}/rules/{rule(sender)}/delete")

    # Mail already in the inboxes, when asked.
    arrive("test", "old-1", "letters@old.test")
    arrive("test", "old-2", "hi@mail.old.test")
    arrive("org", "old-3", "letters@old.test")
    arrive("test", "old-vip", "vip@old.test")
    arrive("test", "old-other", "x@older.test")
    wait(lambda: all(n in rows(s, inbox) for n in ("old-1", "old-2", "old-3", "old-vip", "old-other")), "mail from a sender already in the inboxes")
    s.post(f"{WEB}/rules", data={"sender": "vip@old.test", "node": str(spam)})
    r = s.post(f"{WEB}/rules", data={"sender": "@old.test", "node": str(bosses)})
    button = lambda sender, rs: re.search(rf'value="{re.escape(sender)}".*?(Move \d+ messages? from the inbox|Nothing in the inbox to move)', rs.text, re.S).group(1)
    check(button("@old.test", r) == "Move 3 messages from the inbox" and button("vip@old.test", r) == "Move 1 message from the inbox", "each rule's button says how many, a closer rule's apart")
    s.post(f"{WEB}/rules/{rule('@old.test')}/delete")
    r = s.post(f"{WEB}/rules", data={"sender": "@old.test", "node": str(bosses), "inbox": "1"})
    check(flash(r)[0] == "Rule added, and 3 messages moved.", f"a new rule moves it, when asked: {flash(r)}")
    wait(lambda: {"old-1", "old-2"} <= set(gm_subjects("test", "Bosses")) and "old-3" in gm_subjects("org", "Bosses"), "at the provider, in each account")
    left = rows(s, inbox)
    check(not {"old-1", "old-2", "old-3"} & set(left) and {"old-vip", "old-other"} <= set(left), "a closer rule's mail and others' stay")
    check("old-vip" in gm_subjects("test", "INBOX"), "at the provider too")

    r = s.post(f"{WEB}/rules/{rule('vip@old.test')}/inbox")
    check(flash(r)[0] == "Moved 1 message.", f"a rule's Move inbox mail: {flash(r)}")
    wait(lambda: "old-vip" in gm_subjects("test", "Spam"), "it moved")
    r = s.post(f"{WEB}/rules/{rule('vip@old.test')}/inbox")
    check(flash(r)[0] == "No mail in the inbox follows it." and button("vip@old.test", r) == "Nothing in the inbox to move", "nothing more, and it says so")

    arrive("test", "seen-1", "m@msg.test")
    arrive("test", "seen-2", "m@msg.test")
    first = wait(lambda: rows(s, inbox).get("seen-1") if "seen-2" in rows(s, inbox) else None, "two messages from one sender")
    r = made(first, sender="m@msg.test", node=str(bosses), also="1", inbox="1")
    check(flash(r)[0] == "Rule added, and 2 messages moved." and flash(r)[1] is None, f"from a message: it and the rest, once each: {flash(r)}")
    wait(lambda: {"seen-1", "seen-2"} <= set(gm_subjects("test", "Bosses")), "both at the provider")
    for sender in ("@old.test", "vip@old.test", "m@msg.test"):
        s.post(f"{WEB}/rules/{rule(sender)}/delete")


def unticked_attachments(s, out):
    """An attachment unticked in the compose form stays offered, unticked,
    as the draft is saved again and again without it; ticked again, it's back
    in the draft. A message that isn't sent shows the boxes as they were."""
    form = lambda **f: [(k, (None, str(v))) for k, vs in f.items() for v in (vs if isinstance(vs, list) else [vs])]
    base = dict(**{"from": "org@local.test"}, to="x@y.z", subject="untick-1", html="<p>hi</p>")
    r = s.post(f"{WEB}/compose/draft", files=form(**base) + [("files", ("a.txt", b"A", "text/plain")), ("files", ("b.txt", b"B", "text/plain"))])
    j = r.json()
    check(j["attachments"] == [[0, "a.txt"], [1, "b.txt"]] and j["aside"] == [], f"a draft with two files: {j}")
    d1 = j["draft"]
    j = s.post(f"{WEB}/compose/draft", files=form(**base, draft_id=d1, carry=d1, carried=[0, 1], keep=1)).json()
    check(j["attachments"] == [[0, "b.txt"]] and [n for _, n in j["aside"]] == ["a.txt"], f"a.txt unticked: out of the draft, still offered: {j}")
    d2, aside = j["draft"], j["aside"][0][0]
    j = s.post(f"{WEB}/compose/draft", files=form(**base, draft_id=d2, carry=d2, carried=0, keep=0, aside=aside)).json()
    check(j["attachments"] == [[0, "b.txt"]] and j["aside"] == [[aside, "a.txt"]], f"saved again, the draft it came from gone, still offered: {j}")
    d3 = j["draft"]
    page = s.post(f"{WEB}/compose", files=form(**{**base, "to": ""}, draft_id=d3, carry=d3, carried=0, keep=0, aside=aside)).text
    check("Not sent" in page and re.search(rf'name="aside" value="{aside}"><input type="checkbox" name="take" value="{aside}" title=', page)
          and re.search(r'name="keep" value="0" checked', page), "not sent: the page shows b.txt ticked, a.txt not")
    r = s.post(f"{WEB}/compose/draft", files=form(**base, draft_id=d3, carry=d3, carried=0, keep=0, aside=aside))
    check(r.status_code == 422 and "out of date" in r.json()["error"], f"the page before, gone back to, doesn't lose b.txt in silence: {r.text}")
    d4 = re.search(r'name="draft_id" value="(\d+)"', page)[1]
    j = s.post(f"{WEB}/compose/draft", files=form(**base, draft_id=d4, carry=d4, carried=0, keep=0, aside=aside, take=aside)).json()
    check(j["attachments"] == [[0, "b.txt"], [1, "a.txt"]] and j["aside"] == [], f"ticked again, a.txt is back in the draft: {j}")
    def drafts():
        g = gm_imap("org")
        try:
            g.select("Drafts")
            return len(g.search(None, "SUBJECT", '"untick-1"')[1][0].split())
        finally:
            g.logout()
    wait(lambda: drafts() == 1, "each save replaced the one before: one untick-1 draft at GreenMail")
    from cdp import CHROME, Browser
    if not out or not os.access(CHROME, os.X_OK):
        return
    b = Browser(os.path.join(out, "chrome-untick"), port=9338)
    b.go(f"{WEB}/login")
    b.js(f"document.querySelector('input[name=password]').value = {os.environ['VALET_PASSWORD']!r}; document.querySelector('form').submit()")
    b.settle(1.5)
    b.go(f"{WEB}/compose?draft={j['draft']}", 1.5)
    boxes = lambda: b.js("JSON.stringify([...document.querySelectorAll('.carried label')].map(l => [l.textContent.trim(), l.querySelector('input[type=checkbox]').checked]))")
    check(boxes() == '[["📎 b.txt",true],["📎 a.txt",true]]', f"in the page, a box each, ticked: {boxes()}")

    def saved(what):
        b.js("document.querySelector('form .status').textContent = ''; document.querySelector('[data-save]').click()")
        end = time.time() + 10
        while time.time() < end and not b.js("document.querySelector('form .status').textContent.startsWith('Draft saved')"):
            b.settle(0.2)
        check(b.js("document.querySelector('form .status').textContent.startsWith('Draft saved')"), what)
    box = lambda n: f"[...document.querySelectorAll('.carried label')].find(l => l.textContent.includes('{n}')).querySelector('input[type=checkbox]')"
    b.js(f"{box('a.txt')}.click()")
    saved("a.txt unticked, the draft saved")
    check(boxes() == '[["📎 b.txt",true],["📎 a.txt",false]]', f"a.txt is still there, unticked: {boxes()}")
    b.js(f"{box('a.txt')}.click()")
    saved("ticked again, saved")
    check(boxes() == '[["📎 b.txt",true],["📎 a.txt",true]]', f"both ticked, in the draft: {boxes()}")
    check(not b.errors, f"no script errors: {b.errors}")
    b.close()


PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="


def writing(s, out):
    """What is written isn't lost: a message goes once and whole, or says it
    didn't and stays in Drafts with its files."""
    form = lambda **f: [(k, (None, str(v))) for k, v in f.items()]
    base = lambda **f: form(**{"from": "test@local.test", "to": "org@local.test", "html": "<p>hi</p>", **f})
    drafts = lambda: rows(s, node_id(s, "Drafts"))
    def got(name):
        g = gm_imap("org")
        try:
            g.select("INBOX", readonly=True)
            return len(g.search(None, "SUBJECT", f'"{name}"')[1][0].split())
        finally:
            g.logout()

    # Half-typed or refused, it's kept as it was.
    j = s.post(f"{WEB}/compose/draft", files=base(subject="wr-typed", to="Zoé, jean")).json()
    page = s.get(f"{WEB}/compose", params={"draft": j["draft"]}).text
    check('name="to" value="Zoé, jean"' in page, f"a draft keeps an address half typed: {j}")
    page = s.post(f"{WEB}/compose", files=base(subject="wr-typed", to="jean", draft_id=j["draft"], carry=j["draft"]) + [("files", ("a.csv", b"caf\xe9;1\r\n", "text/csv"))]).text
    kept = (re.search(r'name="draft_id" value="(\d+)"', page) or [0, ""])[1]
    check("“jean” isn&#39;t an email address" in page or "“jean” isn't an email address" in page, "an address that isn't one is named")
    check("kept in Drafts" in page and " 📎 a.csv" in page and "wr-typed" in drafts(), "not sent: the page still has the file, saved in the draft")
    check(s.get(f"{WEB}/msg/{kept}/att/0").content == b"caf\xe9;1\r\n", "a file that isn't UTF-8 keeps its bytes")
    r = s.post(f"{WEB}/compose", files=base(subject="wr-typed", to='"Org, the [one]" <org@local.test>', draft_id=kept, carry=kept, carried=0, keep=0))
    check(flash(r)[0] and flash(r)[0].startswith("Sent from"), f"put right, it goes: {flash(r)}")
    wait(lambda: got("wr-typed") == 1, "it arrives, once")
    check("wr-typed" not in drafts(), "and leaves Drafts")
    page = s.get(f"{WEB}/compose", params={"draft": kept}).text
    check("This draft isn't there any more" in page or "This draft isn&#39;t there any more" in page, "a draft gone is said to be, not shown empty")

    # Pressed twice; the page left at once.
    twice = base(subject="wr-twice", token="tok-1")
    with ThreadPoolExecutor(2) as pool:
        both = list(pool.map(lambda _: requests.post(f"{WEB}/compose", files=twice, cookies=s.cookies), range(2)))
    check(all((flash(r)[0] or "").startswith("Sent from") for r in both), f"Send pressed twice says Sent twice: {[flash(r) for r in both]}")
    body = requests.Request("POST", f"{WEB}/compose", files=base(subject="wr-left", token="tok-2"), cookies=s.cookies).prepare()
    host, port = urlsplit(WEB).hostname, urlsplit(WEB).port
    def raw(data, close_after=0.0):
        with socket.create_connection((host, port)) as c:
            c.sendall(b"POST /compose HTTP/1.1\r\nHost: x\r\n" + b"".join(f"{k}: {v}\r\n".encode() for k, v in body.headers.items()) + b"\r\n" + data)
            time.sleep(close_after)
    raw(body.body, 0.03)
    wait(lambda: got("wr-left") == 1, "the page left just after Send: it still goes")
    check(got("wr-twice") == 1, "pressed twice, it went once")
    # Cut off on the way.
    body = requests.Request("POST", f"{WEB}/compose", files=base(subject="wr-cut") + [("files", ("b.bin", b"B" * 200_000, "application/octet-stream"))], cookies=s.cookies).prepare()
    raw(body.body[:100_000])
    big = s.post(f"{WEB}/compose", files=base(subject="wr-cut") + [("files", ("b.bin", b"B" * (65 << 20), "application/octet-stream"))])
    check(big.status_code == 400 and "too big" in big.text, f"over 64 MB: said, {big.status_code}")

    # An image pasted in the text.
    img = f'<p>see <img src="data:image/png;base64,{PNG}"> here</p>'
    j = s.post(f"{WEB}/compose/draft", files=base(subject="wr-image", html=img)).json()
    check(j["attachments"] == [], f"an image in the text isn't listed as attached: {j}")
    check(f"data:image/png;base64,{PNG}" in s.get(f"{WEB}/compose", params={"draft": j["draft"]}).text, "the draft opened again still shows it")
    s.post(f"{WEB}/compose", files=base(subject="wr-image", html=img, draft_id=j["draft"], carry=j["draft"]))
    wait(lambda: got("wr-image") == 1, "sent")
    time.sleep(1)
    check(got("wr-cut") == 0, "what was cut off or too big didn't go, not even in part")
    inbox = node_id(s, "INBOX")
    s.post(f"{WEB}/mail/refresh")
    m = rows(s, inbox)["wr-image"]
    shown = re.search(r'src="(/msg/\d+/cid/[^"]+)"', s.get(f"{WEB}/msg/{m}/html").text)
    check(shown and s.get(f"{WEB}{shown[1]}").content == base64.b64decode(PNG), "it arrives in its place in the text")
    fwd = s.get(f"{WEB}/compose", params={"forward": m}).text
    check(f"data:image/png;base64,{PNG}" in fwd and 'name="carried"' not in fwd, "forwarded, it stays there")
    # Answering a message of mine goes on with who it was for.
    j = s.post(f"{WEB}/compose/draft", files=form(**{"from": "test@local.test", "to": "Zoé <zoe@acme.test>", "cc": "bob@acme.test, org@local.test", "subject": "wr-mine", "html": "<p>hi</p>"})).json()
    reply = s.get(f"{WEB}/compose", params={"all": j["draft"]}).text
    check('name="cc" value="bob@acme.test"' in reply and 'name="to" value="Zoé &lt;zoe@acme.test&gt;"' in reply and '<option value="test@local.test" selected' in reply, "a reply to what I sent goes to whom I wrote")

    from cdp import CHROME, Browser
    if not out or not os.access(CHROME, os.X_OK):
        return
    b = Browser(os.path.join(out, "chrome-writing"), port=9339)
    b.go(f"{WEB}/login")
    b.js(f"document.querySelector('input[name=password]').value = {os.environ['VALET_PASSWORD']!r}; document.querySelector('form').submit()")
    b.settle(1.5)

    def until(expr, what):
        end = time.time() + 12
        while time.time() < end and not b.js(expr):
            b.settle(0.1)
        check(b.js(expr), what)

    b.go(f"{WEB}/compose", 1.5)
    b.js("window.f = document.querySelector('form.write'); f.elements.to.value = 'org@local.test'; f.elements.subject.value = 'wr-page';"
         "f.querySelector('.editor').innerHTML = '<div>typed</div>';"
         "window.pick = (...names) => { const d = new DataTransfer(); for (const x of f.elements.files.files) d.items.add(x); names.forEach(n => d.items.add(new File([n], n))); f.elements.files.files = d.files; f.dispatchEvent(new Event('change')) };"
         "pick('one.txt'); document.querySelector('[data-save]').click(); pick('two.txt')")
    until("document.querySelector('.carried').textContent.includes('one.txt')", "a file picked is saved in the draft")
    check(b.js("[...f.elements.files.files].map(x => x.name)") == ["two.txt"], "one picked while it was saving stays picked")
    check(b.js("location.search") == f"?draft={b.js('f.elements.draft_id.value')}", "the address is the draft's")
    until("document.querySelector('.carried').textContent.includes('two.txt')", "and is saved next")
    b.go(b.js("location.href"), 1.5)
    check(b.js("document.querySelector('.editor').textContent.trim() === 'typed' && document.querySelectorAll('.carried label').length === 2"), "reloaded, the page has the text and both files")
    b.js("{ const s = document.querySelector('button[name=send]'); s.click(); s.click() }")
    until("location.pathname.startsWith('/box/') || location.pathname.startsWith('/inbox')", "Send, pressed twice")
    wait(lambda: got("wr-page") == 1, "it goes, once")
    check("wr-page" not in drafts(), "no draft is left")
    # Left without saving, by going elsewhere in valet.
    b.go(f"{WEB}/compose", 1.5)
    b.js("{ const f = document.querySelector('form.write'); f.elements.subject.value = 'wr-leave'; f.dispatchEvent(new Event('input')); location.href = '/settings' }")
    wait(lambda: "wr-leave" in drafts(), "leaving the page keeps what was written")
    time.sleep(1)
    check(s.get(f"{WEB}/box/{node_id(s, 'Drafts')}").text.count("wr-leave") == 1 or list(drafts()).count("wr-leave") == 1, "once")
    check(not b.errors, f"no script errors: {b.errors}")
    b.close()


def answered_in_an_app(s):
    """Invitations answered in a calendar app, over CalDAV: answered in valet
    too, the organizer told once. Returns the checks that take a while."""
    auth = (os.environ["VALET_USER"], os.environ["VALET_PASSWORD"])
    g = gm_imap("test")
    for name in ("app-yes", "app-no", "app-mails"):
        g.append("INBOX", None, None, (
            f"From: Org <org@local.test>\r\nTo: test@local.test\r\nSubject: Invitation: {name}\r\nMessage-ID: <{name}@e2e>\r\nMIME-Version: 1.0\r\n"
            "Content-Type: text/calendar; method=REQUEST; charset=utf-8\r\n\r\nBEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\n"
            f"UID:{name}@e2e\r\nSEQUENCE:0\r\nDTSTAMP:20261001T100000Z\r\nDTSTART:20991210T100000Z\r\nDTEND:20991210T110000Z\r\nSUMMARY:{name}\r\n"
            "ORGANIZER:mailto:org@local.test\r\nATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:test@local.test\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n").encode())
    g.logout()
    s.post(f"{WEB}/mail/refresh")
    events = lambda: {e["title"]: e for e in s.get(f"{WEB}/calendar/month/2099-12").json()["events"] if e["title"].startswith("app-") and not e.get("refused")}
    wait(lambda: len(events()) == 3, "three invitations, on the calendar")

    def save(name, answer, to):
        e = events()[name]
        url = lambda cal: f"{WEB}/dav/cal/{cal}/{requests.utils.quote(e['name'])}"
        r = requests.get(url(e["calendar"]), auth=auth)
        body = r.text.replace("PARTSTAT=NEEDS-ACTION", f"PARTSTAT={answer}")
        assert body != r.text, r.text
        return requests.put(url(to), data=body.encode(), auth=auth, headers={"Content-Type": "text/calendar"}).status_code

    check(save("app-yes", "ACCEPTED", "calendar") == 201, "accepted in an app, into a calendar")
    check(save("app-no", "DECLINED", "invitations") == 204, "another declined")
    # An app that emails the organizer itself, through valet.
    m = smtplib.SMTP("127.0.0.1", 11587)
    m.login(*auth)
    m.sendmail("test@local.test", ["org@local.test"], (
        "From: test@local.test\r\nTo: org@local.test\r\nSubject: Accepted: app-mails\r\nMessage-ID: <app-reply@e2e>\r\nMIME-Version: 1.0\r\n"
        "Content-Type: text/calendar; method=REPLY\r\n\r\nBEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REPLY\r\nBEGIN:VEVENT\r\nUID:app-mails@e2e\r\nSEQUENCE:0\r\n"
        "DTSTART:20991210T100000Z\r\nORGANIZER:mailto:org@local.test\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:test@local.test\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"))
    m.quit()
    check(save("app-mails", "ACCEPTED", "calendar") == 201, "a third accepted, the app having emailed the organizer")
    page = s.get(f"{WEB}/invitations").text
    waiting = re.findall(r"app-(?:yes|no|mails)", page)
    check(not waiting, f"none waits in valet: {waiting}")
    check(set(events()) == {"app-yes", "app-mails"} and not any(e["unanswered"] for e in events().values()), f"the declined one is off the calendar: {events()}")

    def told():
        def got(subject):
            g = gm_imap("org")
            try:
                g.select("INBOX", readonly=True)
                return len(g.search(None, "SUBJECT", f'"{subject}"')[1][0].split())
            finally:
                g.logout()
        wait(lambda: got("Accepted: app-yes") and got("Declined: app-no"), "the organizer is told of both")
        check([got("Accepted: app-yes"), got("Declined: app-no"), got("Accepted: app-mails")] == [1, 1, 1], "once each, and not again what the app emailed")
    return told


def stays_logged_in(s):
    """The login lasts a year from the last page opened."""
    renewed = lambda r: "Max-Age=31536000" in r.headers.get("set-cookie", "")
    get = lambda path, **k: requests.get(f"{WEB}{path}", allow_redirects=False, **k)
    check(renewed(get("/settings", cookies=s.cookies)) and not renewed(get("/calendar/alarms.json", cookies=s.cookies)), "a page opened renews the login")
    wrong = {"valet_session": "wrong"}
    check("set-cookie" not in get("/login", cookies=wrong).headers and get("/settings", cookies=wrong).status_code == 303, "a wrong one isn't")
    r = requests.post(f"{WEB}/logout", cookies=s.cookies, allow_redirects=False)
    check("Max-Age=0" in r.headers["set-cookie"] and not renewed(r), "logging out ends it")


def search_delay(s, inbox):
    """How long typing a search waits: a setting, 100 ms at first, for the mail's and the invitations' pages."""
    delay = lambda: {re.search(r'data-delay="(\d+)"', s.get(f"{WEB}{p}").text).group(1) for p in (f"/box/{inbox}", "/invitations")}
    check(delay() == {"100"} and 'name="delay"' in s.get(f"{WEB}/settings").text, "100 ms at first, set in Settings")
    r = s.post(f"{WEB}/settings/search", data={"delay": "250"})
    check(flash(r)[0] == "Search waits 250 ms after typing now." and delay() == {"250"}, "saved: both pages wait that long")
    for bad in ("abc", "5000", "-1"):
        r = s.post(f"{WEB}/settings/search", data={"delay": bad})
        check(flash(r)[1] and delay() == {"250"}, f"{bad!r} refused")
    r = s.post(f"{WEB}/settings/search", data={"delay": "0"})
    check(flash(r)[0] == "Search follows every key now." and delay() == {"0"}, "0: every key")
    s.post(f"{WEB}/settings/search", data={"delay": "100"})


def filter_menu(s, inbox, out):
    """The Filter menu in Chrome: opens, suggests, applies each choice in place, shows its chips."""
    from cdp import Browser
    shots = os.path.join(out, "shots")
    os.makedirs(shots, exist_ok=True)
    b = Browser(os.path.join(out, "chrome-filters"), port=9335)
    b.go(f"{WEB}/login")
    b.js(f"document.querySelector('input[name=password]').value = {os.environ['VALET_PASSWORD']!r}; document.querySelector('form').submit()")
    b.settle(1.5)
    b.go(f"{WEB}/box/{inbox}", 1.5)

    def until(expr, what):
        end = time.time() + 10
        while time.time() < end and not b.js(expr):
            b.settle(0.2)
        check(b.js(expr), what)

    check(b.js("!document.querySelector('.filter .panel').checkVisibility()"), "the menu starts closed")
    b.js("document.querySelector('details.filter > summary').click()")
    check(b.js("document.querySelector('.filter .panel').checkVisibility() && getComputedStyle(document.querySelector('.filter .panel')).position === 'absolute'"), "Filter opens its menu")
    b.js("window.samePage = true")
    b.js("{ const i = document.querySelector('input[name=q]'); i.value = 'ahead'; i.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })) }")
    until("new URLSearchParams(location.search).get('q') === 'ahead' && JSON.stringify([...document.querySelectorAll('.list .subject')].map(e => e.textContent)) === '[\"ahead\"]'",
          "the search applies on Enter")
    check(b.js("window.samePage === true"), "in place")
    b.js("{ const i = document.querySelector('input[name=q]'); i.value = ''; i.dispatchEvent(new Event('search')) }")
    until("!location.search.includes('q=') && document.querySelectorAll('.list .subject').length > 1", "emptied with its ✕: everything again")
    # As it's typed, without Enter; busy meanwhile.
    b.js("window.sawBusy = false; new MutationObserver(() => { if (document.querySelector('form.toolbar.searching') && document.querySelector('.split.searching')) window.sawBusy = true; })"
         ".observe(document.body, { attributes: true, subtree: true, attributeFilter: ['class'] })")
    b.js("{ const i = document.querySelector('input[name=q]'); i.focus(); i.value = 'ahe'; i.dispatchEvent(new Event('input', { bubbles: true })) }")
    until("new URLSearchParams(location.search).get('q') === 'ahe' && JSON.stringify([...document.querySelectorAll('.list .subject')].map(e => e.textContent)) === '[\"ahead\"]'",
          "the search applies as it's typed, after a pause (a word's start)")
    check(b.js("window.sawBusy && !document.querySelector('.searching') && document.activeElement.name === 'q'"), "busy while searching, not after; the field keeps the focus")
    b.js("{ const i = document.querySelector('input[name=q]'); i.value = ''; i.dispatchEvent(new Event('search')) }")
    until("!location.search.includes('q=') && document.querySelectorAll('.list .subject').length > 1", "emptied again")
    b.js("document.querySelector('input[name=read][value=unread]').click()")
    until("new URLSearchParams(location.search).get('read') === 'unread' && ![...document.querySelectorAll('.list .subject')].some(e => e.textContent === 'ahead')",
          "Unread applies at once, without Apply")
    check(b.js("window.samePage && document.querySelector('details.filter').open"), "the list swapped in place, the menu still open")
    check(b.js("document.querySelector('details.filter > summary .count')?.textContent") == "1", "the button counts it")
    b.js("{ const i = document.getElementById('filter-from'); i.focus(); i.value = 'zo'; i.dispatchEvent(new Event('input')) }")
    until("!document.getElementById('suggest-from').hidden && (document.querySelector('#suggest-from li')?.textContent || '').includes('zoe@acme.test')", "From suggests as it is typed")
    b.shot(f"{shots}/filter-menu.png")
    key = lambda k: b.js(f"document.getElementById('filter-from').dispatchEvent(new KeyboardEvent('keydown', {{ key: {k!r}, bubbles: true, cancelable: true }}))")
    key("ArrowDown")
    check(b.js("document.querySelector('#suggest-from li').getAttribute('aria-selected')") == "true", "arrows go through the suggestions")
    key("Enter")
    check(b.js("document.getElementById('filter-from').value") == "zoe@acme.test" and b.js("document.getElementById('suggest-from').hidden"), "Enter picks one")
    until("location.search === '?page=0&read=unread&from=zoe%40acme.test'", "picking applies it; only what is on goes in the address")
    until("JSON.stringify([...document.querySelectorAll('.list .subject')].map(e => e.textContent)) === '[\"filt-att\"]'", "the list is filtered")
    b.js("{ const w = document.querySelector('select[name=when]'); w.value = 'custom'; w.dispatchEvent(new Event('change', { bubbles: true })) }")
    check(b.js("getComputedStyle(document.querySelector('.filter .range')).display") == "flex", "Between dates shows the two dates")
    b.js("{ const w = document.querySelector('select[name=when]'); w.value = ''; w.dispatchEvent(new Event('change', { bubbles: true })) }")
    until("location.search === '?page=0&read=unread&from=zoe%40acme.test'", "back to any time")
    check(b.js("window.samePage && document.querySelector('details.filter').open && !document.querySelector('.filter .foot button')"), "all in place, the menu open, no Apply button")
    check(b.js("[...document.querySelectorAll('.filters-on a.chip')].map(a => a.firstChild.textContent)") == ["Unread", "From: zoe@acme.test"], "with its chips")
    b.shot(f"{shots}/filtered.png")
    b.js("document.querySelector('details.filter > summary').click()")
    b.js("document.querySelector('.list').click()")
    check(not b.js("document.querySelector('details.filter').open"), "a click elsewhere closes the menu")
    b.js("document.querySelector('.filters-on a.chip').click()")
    b.settle(1.5)
    check(b.js("new URLSearchParams(location.search).toString()") == "page=0&from=zoe%40acme.test", "a chip's ✕ removes that filter only")
    check(not b.errors, f"no script errors: {b.errors}")
    b.close()


main()
