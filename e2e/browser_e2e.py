"""The calendar page and the installable app in a real (headless) Chrome:
views drawn without script errors, the event form, the pattern editor,
times in the zone of the settings (the browser is in New York, valet in
Paris), then, with valet stopped, reading offline.

  browser_e2e.py online <dir>    (after calendar_e2e.py, valet running)
  browser_e2e.py offline <dir>   (valet stopped)
Screenshots land in <dir>/shots."""

import os
import sys
import time
from datetime import date, datetime, timedelta
from zoneinfo import ZoneInfo

from cdp import Browser
from common import WEB, check

phase, out = sys.argv[1], sys.argv[2]
shots = os.path.join(out, "shots")
os.makedirs(shots, exist_ok=True)
profile = os.path.join(out, "chrome")
# calendar_e2e.py's events start in three days.
day = (date.today() + timedelta(days=3)).isoformat()


def wait(b, expr, what, timeout=10):
    end = time.time() + timeout
    while time.time() < end:
        if b.js(expr):
            print(f"ok: {what}")
            return
        b.settle(0.3)
    check(False, what)


def ev_text(b, title):
    return b.js(f"[...document.querySelectorAll('.cal-week .ev')].find(e => e.textContent.includes({title!r}))?.querySelector('.t')?.textContent || ''")


def ev_title(b, title):
    return b.js(f"[...document.querySelectorAll('.cal-week .ev')].find(e => e.textContent.includes({title!r}))?.title || ''")


def online():
    b = Browser(profile, zone="America/New_York")
    b.go(f"{WEB}/login")
    b.js(f"document.querySelector('input[name=password]').value = {os.environ['VALET_PASSWORD']!r}; document.querySelector('form').submit()")
    b.settle(1.5)
    b.go(f"{WEB}/calendar#week/{day}", 2)
    wait(b, "!!document.querySelector('.cal-week .grid')", "the week view is drawn")
    wait(b, "document.querySelectorAll('.cal-week .ev').length > 0", "with its events")
    check(b.js("Intl.DateTimeFormat().resolvedOptions().timeZone") == "America/New_York", "the browser is in New York")
    check(ev_text(b, "Standup (team)").startswith("09:30"), f"09:30 in Paris shows as 09:30, not New York's time ({ev_text(b, 'Standup (team)')!r})")
    check(b.js("document.querySelector('.cal-zone')?.textContent") == "Paris time", "the bar says the times are Paris time")
    tops = b.js("[...new Set([...document.querySelectorAll('.cal-week .ev')].filter(e => e.textContent.includes('Standup (team)')).map(e => e.style.top))]")
    check(len(tops) == 1, f"every standup at the same height, days of daylight saving too ({tops})")
    hover = ev_title(b, "Standup (team)")
    check("Paris time (Europe/Paris, " in hover and "On this device (New York time)" in hover, f"an event's hover names the zone, and the device's time: {hover!r}")
    # The pattern an event follows: a bell in its color, said on hover.
    badge = b.js("(() => { const a = [...document.querySelectorAll('.cal-week .ev')].find(e => e.textContent.includes('Deep work'))?.querySelector('.alert'); return a ? [a.title, getComputedStyle(a, '::before').backgroundColor] : null })()")
    check(badge and badge[0].startswith("Alerts: Focus (5 min before), by the #tag") and badge[1] == "rgb(124, 58, 237)", f"Deep work's badge, in Focus's color: {badge}")
    check("Alerts: Focus" in ev_title(b, "Deep work"), "the event's hover names its alerts too")
    check(not b.js("[...document.querySelectorAll('.cal-week .ev')].find(e => e.textContent.includes('Standup (team)')).querySelector('.alert')"), "no badge without a pattern")
    check(b.js("[...document.querySelectorAll('.cal-patterns > span')].map(s => s.textContent).join(',')") == "Birthday,Focus,Odd,Wake", "the patterns' colors explained by the calendars")
    b.shot(f"{shots}/week.png")
    b.js(f"location.hash = 'month/{day}'")
    wait(b, "document.querySelectorAll('.cal-month .cell').length >= 28", "the month view is drawn")
    b.shot(f"{shots}/month.png")
    b.js(f"location.hash = 'day/{day}'")
    wait(b, "document.querySelectorAll('.cal-week .col').length === 1", "the day view is drawn")

    # A new event through the form.
    b.js("[...document.querySelectorAll('.cal-bar button')].find(x => x.textContent === 'New event').click()")
    wait(b, "document.querySelector('dialog.cal-dlg').open && !!document.querySelector('dialog form [name=title]')", "the form opens")
    # 24-hour times, though this browser speaks English (its own time field would say AM/PM).
    check(b.js("navigator.language").startswith("en") and b.js("[...document.querySelectorAll('dialog form [name$=_time]')].map(t => t.type + ' ' + t.value).join()") == "text 09:00,text 10:00",
          f"the form's times are 24-hour fields: {b.js('[...document.querySelectorAll(`dialog form [name$=_time]`)].map(t => t.type + ` ` + t.value).join()')}")
    typed = b.js("""(() => { const t = document.querySelector('dialog form [name=start_time]'); const out = [];
        for (const v of ['930', '9h30', '21.5', '7', '25:00']) { t.value = v; t.dispatchEvent(new Event('input')); t.dispatchEvent(new Event('change')); out.push(t.value + (t.validity.valid ? '' : '!')); }
        return out.join() })()""")
    check(typed == "09:30,09:30,21.5!,07:00,25:00!", f"times typed as people do are understood, the others refused: {typed}")
    check(b.js("document.getElementById('valet-times').options.length") == 96, "every quarter of an hour offered")
    b.js("const f = document.querySelector('dialog form'); f.title.value = 'Made in the browser'; f.location.value = 'Teams: https://teams.microsoft.com/l/meetup-join/19%3ameeting_e2e/0'; for (const [n, v] of [['start_time', '14'], ['end_time', '1515']]) { f[n].value = v; f[n].dispatchEvent(new Event('input')); f[n].dispatchEvent(new Event('change')); }")
    b.shot(f"{shots}/form.png")
    b.js("document.querySelector('dialog form').requestSubmit()")
    wait(b, "!document.querySelector('dialog.cal-dlg').open", "saved and closed")
    wait(b, "[...document.querySelectorAll('.cal-week .ev')].some(e => e.textContent.includes('Made in the browser'))", "it shows at once")
    check(not b.js("/\\b[AP]M\\b/.test(document.querySelector('.cal-week').textContent)"), "no AM/PM in the calendar")
    check(" 14:00" in ev_title(b, "Made in the browser") or "14:00" in b.js("[...document.querySelectorAll('.cal-week .ev')].find(e => e.textContent.includes('Made in the browser')).textContent"),
          "its time, 24-hour")
    b.js("[...document.querySelectorAll('.cal-week .ev')].find(e => e.textContent.includes('Made in the browser')).click()")
    wait(b, "document.querySelector('dialog.cal-dlg h2')?.textContent === 'Made in the browser'", "its card opens")
    check("14:00" in b.js("document.querySelector('dialog .meta').textContent"), "with its time")
    check("Paris time" in b.js("document.querySelector('dialog .meta').textContent"), "and its zone")
    check("null" not in b.js("document.querySelector('dialog.cal-dlg').textContent"), "nothing missing shows as null")
    join = b.js("(() => { const a = document.querySelector('dialog.cal-dlg a.join'); return a && [a.textContent, a.getAttribute('href'), a.target].join(' ') })()")
    check(join == "Join · Teams https://teams.microsoft.com/l/meetup-join/19%3ameeting_e2e/0 _blank", f"its meeting joined from the card, in a tab: {join}")
    made = b.js(f"fetch('/calendar/month/{day[:7]}').then(r => r.json()).then(j => j.events.find(e => e.title === 'Made in the browser').start)")
    paris = int(datetime.fromisoformat(f"{day}T14:00").replace(tzinfo=ZoneInfo("Europe/Paris")).timestamp())
    check(made == paris, "typed at 14:00 in a New York browser, saved as 14:00 in Paris")
    b.shot(f"{shots}/card.png")
    b.js("document.querySelector('dialog.cal-dlg').close()")

    # An agenda link (what a desktop bar opens) opens that event's card.
    url = b.js(f"fetch('/api/agenda?from={day}').then(r => r.json()).then(j => j.events.find(e => e.title === 'Made in the browser').url)")
    check(url.startswith(f"{WEB}/calendar#day/{day}/") and url.endswith(".ics"), f"the agenda gives its link: {url}")
    b.go(f"{WEB}/inbox", 1)
    b.go(url, 2)
    wait(b, "document.querySelector('dialog.cal-dlg')?.open && document.querySelector('dialog.cal-dlg h2')?.textContent === 'Made in the browser'", "the link opens its card")
    check(b.js("location.hash") == f"#day/{day}", "the address is the day's again")
    b.js("document.querySelector('dialog.cal-dlg').close()")

    # Birthdays: the list, then one added with its age, the next one said.
    b.js("document.querySelector('.cal-bar .bd-open').click()")
    wait(b, "document.querySelector('dialog.cal-dlg h2')?.textContent === 'Birthdays' && document.querySelectorAll('.bd-row').length > 0", "the birthdays open from the bar")
    check("Bob" in b.js("document.querySelector('.bd-list').textContent"), "with those saved")
    b.js("{ const q = document.querySelector('.bd-head input'); q.value = 'zz'; q.dispatchEvent(new Event('input')) }")
    check(b.js("document.querySelector('.bd-list').textContent") == "No one by that name.", "searched as typed")
    b.js("{ const q = document.querySelector('.bd-head input'); q.value = 'De'; q.dispatchEvent(new Event('input')) }")
    b.js("[...document.querySelectorAll('.bd-head button')].find(x => x.textContent === '+ Add').click()")
    wait(b, "document.querySelector('dialog.cal-dlg h2')?.textContent === 'New birthday'", "the form")
    check(b.js("document.querySelector('dialog form').person.value") == "De", "the name searched for, to start from")
    tomorrow = date.today() + timedelta(days=1)
    b.js(f"""{{ const f = document.querySelector('dialog form'); f.person.value = 'Dee';
      f.day.value = '{tomorrow.day}'; f.month.value = '{tomorrow.month}'; f.month.dispatchEvent(new Event('change'));
      const age = f.querySelector('[aria-label="Age now"]'); age.value = '30'; age.dispatchEvent(new Event('input')) }}""")
    check(b.js("document.querySelector('dialog form').year.value") == str(tomorrow.year - 31 if tomorrow.year == date.today().year else tomorrow.year - 30), "the age gives the birth year (not had this year's yet)")
    preview = b.js("document.querySelector('.bd-preview').textContent")
    check("(tomorrow)" in preview and preview.endswith("turns 31"), f"the next one said, with its age: {preview!r}")
    b.shot(f"{shots}/birthday-form.png")
    b.js("{ const y = document.querySelector('dialog form').year; y.value = ''; y.dispatchEvent(new Event('input')) }")
    check(b.js("document.querySelector('[aria-label=\"Age now\"]').value") == "" and "turns" not in b.js("document.querySelector('.bd-preview').textContent"), "no year, no age")
    b.js(f"{{ const y = document.querySelector('dialog form').year; y.value = '{tomorrow.year - 31}'; y.dispatchEvent(new Event('input')) }}")
    check(b.js("document.querySelector('[aria-label=\"Age now\"]').value") == "30", "the year gives the age back")
    b.js("document.querySelector('dialog form').requestSubmit()")
    wait(b, "document.querySelector('dialog.cal-dlg h2')?.textContent === 'Birthdays' && document.querySelector('.bd-row .bd-name')?.textContent === 'Dee'", "saved: first of the list")
    check(b.js("document.querySelector('.bd-row .bd-when').textContent") == "Tomorrow · turns 31", "tomorrow, turning 31")
    b.shot(f"{shots}/birthdays.png")
    b.js("document.querySelector('dialog.cal-dlg').close()")

    # Times the server writes: the zone on hover, and the device's when first hovered.
    b.go(f"{WEB}/events")
    check("Paris time (Europe/Paris, " in b.js("document.querySelector('time[datetime]')?.title || ''"), "the Events page's times name their zone")
    b.js("document.querySelector('time[datetime]').dispatchEvent(new MouseEvent('mouseover', { bubbles: true }))")
    check("On this device (New York time)" in b.js("document.querySelector('time[datetime]').title"), "and give the device's time on hover")
    check("Paris time" in b.js("[...document.querySelectorAll('td span[title]')].find(s => s.textContent.startsWith('Every'))?.title || ''"), "a series' rule names its zone on hover")

    # Another zone, from the settings.
    b.go(f"{WEB}/settings")
    check(b.js("document.getElementById('zone').value") == "Europe/Paris", "Paris until changed")
    wait(b, "!document.getElementById('zone-here').hidden", "the settings offer the device's zone")
    b.js("document.getElementById('zone-here').click()")
    b.settle(1.5)
    check("Times are shown in New York time now." in b.js("document.body.textContent"), "the device's zone is saved")
    b.go(f"{WEB}/calendar#week/{day}", 2)
    wait(b, "document.querySelector('.cal-zone')?.textContent === 'New York time'", "the calendar follows it")
    wait(b, "!!document.querySelector('.cal-week .ev')", "the week is drawn again")
    # The week's first standup (its Monday, or the series' first day), in New York: 5 or 6 hours earlier, as daylight saving goes.
    first = max(date.fromisoformat(day) - timedelta(days=date.fromisoformat(day).weekday()), date.fromisoformat(day))
    ny = datetime.combine(first, datetime.min.time().replace(hour=9, minute=30), ZoneInfo("Europe/Paris")).astimezone(ZoneInfo("America/New_York")).strftime("%H:%M")
    check(ev_text(b, "Standup (team)").startswith(ny), f"09:30 in Paris is {ny} in New York ({ev_text(b, 'Standup (team)')!r})")
    check("On this device" not in ev_title(b, "Standup (team)"), "no second time when the device is in the zone shown")
    b.go(f"{WEB}/settings")
    b.js("const z = document.getElementById('zone'); z.value = 'Mars/Olympus'; z.form.submit()")
    b.settle(1.5)
    check("is not a time zone" in b.js("document.body.textContent"), "a zone that isn't one is refused")
    b.js("const z = document.getElementById('zone'); z.value = 'Europe/Paris'; z.form.submit()")
    b.settle(1.5)
    check("Times are shown in Paris time now." in b.js("document.body.textContent"), "back to Paris")

    # The service worker, and months kept ahead.
    b.go(f"{WEB}/calendar", 3)
    wait(b, "!!navigator.serviceWorker.controller", "the service worker runs the page")
    wait(b, "caches.open('valet-data').then(c => c.keys()).then(k => k.length >= 8)", "eight months kept for offline", 20)
    for page in ["/inbox", "/settings", "/invitations"]:
        b.go(WEB + page)
    wait(b, "caches.open('valet-pages').then(c => c.keys()).then(k => k.length >= 3)", "visited pages kept")

    # The mail sidebar: folders start closed, but for the way to the one shown.
    b.go(f"{WEB}/inbox", 1)
    for name, parent in [("Work", None), ("Clients", "Work"), ("Acme", "Clients")]:
        pid = b.js(f"[...document.querySelectorAll('.folders .node')].find(n => n.querySelector('.name').textContent === {parent!r})?.dataset.id || ''") if parent else ""
        b.js(f"fetch('/tree', {{ method: 'POST', body: new URLSearchParams({{ name: {name!r}, parent: {pid!r} }}) }}).then(() => location.reload())")
        b.settle(1)
    node = lambda name: f"[...document.querySelectorAll('.folders .node')].find(n => n.querySelector('.name').textContent === {name!r})"
    check(b.js(f"!{node('Work')}.hidden && {node('Clients')}.hidden && {node('Acme')}.hidden"), "folders inside others start hidden")
    check(b.js("getComputedStyle(document.body).overflow === 'hidden' && getComputedStyle(document.querySelector('.pane')).overflowY === 'hidden' && getComputedStyle(document.querySelector('.pane > .split')).overflowY === 'auto'"),
          "the list scrolls, under its toolbar, not the page nor the toolbar")
    check(b.js("getComputedStyle(document.querySelector('nav.folders')).overflowY === 'visible' && getComputedStyle(document.querySelector('nav.folders > .tree')).overflowY === 'auto' && !document.querySelector('nav.folders > .tree a.compose')"),
          "the folders scroll under Write, not Write")
    check(b.js("getComputedStyle(document.querySelector('.folders a.folder')).textAlign") == "left", "folder names are aligned left")
    b.js(f"{node('Work')}.querySelector('button.twisty').click()")
    check(b.js(f"!{node('Clients')}.hidden && {node('Acme')}.hidden"), "opening Work shows Clients only")
    acme = b.js(f"{node('Acme')}.querySelector('a').getAttribute('href')")
    b.js("sessionStorage.clear()")
    b.go(WEB + acme, 1)
    check(b.js(f"!{node('Acme')}.hidden && {node('Acme')}.querySelector('a.folder.on') !== null"), "in Acme, the way to it is open")
    b.shot(f"{shots}/sidebar.png")

    # The bar's links sit at the same place on every page.
    spots = {}
    for page in ["/inbox", "/calendar", "/invitations", "/settings", "/patterns"]:
        b.go(WEB + page, 1.5)
        spots[page] = b.js("[...document.querySelectorAll('header nav > a, header nav > form')].map(e => Math.round(e.getBoundingClientRect().left) + ':' + Math.round(e.getBoundingClientRect().top)).join(' ')")
        check(b.js("document.querySelector('header').getBoundingClientRect().right === innerWidth && document.scrollingElement.scrollHeight <= innerHeight"),
              f"{page}: the bar spans the window, which doesn't scroll itself (no strip on the side)")
    check(len(set(spots.values())) == 1, f"the bar doesn't move from page to page: {spots}")
    b.js("document.querySelector('main').append(Object.assign(document.createElement('div'), { style: 'height:3000px' }))")
    check(b.js("(m => m.scrollHeight > m.clientHeight && getComputedStyle(m).overflowY === 'auto')(document.querySelector('main')) && document.scrollingElement.scrollHeight <= innerHeight"),
          "a long page scrolls under the bar, not the window")
    # Large screens: the mail uses the room, nothing squeezed or scrolling sideways.
    for w, h in [(2560, 1440), (3840, 2160)]:
        b.call("Emulation.setDeviceMetricsOverride", width=w, height=h, deviceScaleFactor=1, mobile=False)
        b.go(f"{WEB}/inbox", 1.5)
        size = b.js("[document.querySelector('.mail').getBoundingClientRect().width, document.querySelector('.pane').getBoundingClientRect().width]")
        check(size[0] > 1900 and size[1] > 1600 and not b.js("(p => p.scrollWidth > p.clientWidth)(document.querySelector('.pane'))"),
              f"on a {w}px-wide screen the mail spreads out (mail, list widths: {size})")
    b.call("Emulation.clearDeviceMetricsOverride")

    # The pattern editor: rows, not a typed list.
    b.go(f"{WEB}/patterns")
    href = b.js("[...document.querySelectorAll('td a[href^=\"/patterns/\"]')].find(a => a.textContent === 'Wake').getAttribute('href')")
    b.go(WEB + href)
    wait(b, "document.querySelectorAll('.alert-row').length === 2", "the Wake pattern shows two alert rows")
    b.js("[...document.querySelectorAll('.alert-add button')][0].click()")
    b.js("const r = [...document.querySelectorAll('.alert-row')].pop(); r.querySelector('input').value = 30; r.querySelectorAll('select')[0].value = 'm'")
    b.shot(f"{shots}/pattern.png")
    b.js("document.querySelector('[data-alerts]').closest('form').requestSubmit()")
    b.settle(1.5)
    check("30 min before" in b.js("document.body.textContent"), "a row added in the editor is saved")
    check(not b.errors, f"no script errors: {b.errors}")
    b.close()

    # A phone.
    p = Browser(profile + "-phone", width=390, height=844, port=9334, mobile=True)
    p.go(f"{WEB}/login")
    p.js(f"document.querySelector('input[name=password]').value = {os.environ['VALET_PASSWORD']!r}; document.querySelector('form').submit()")
    p.settle(1.5)
    p.go(f"{WEB}/calendar#month/{day}", 2)
    wait(p, "document.querySelectorAll('.cal-month .cell').length >= 28", "the month view on a phone")
    p.shot(f"{shots}/phone-month.png")
    p.js(f"location.hash = 'day/{day}'")
    wait(p, "!!document.querySelector('.cal-week .col')", "the day view on a phone")
    p.shot(f"{shots}/phone-day.png")
    check(not p.errors, f"no script errors on the phone: {p.errors}")
    p.close()


def offline():
    b = Browser(profile)
    b.go(f"{WEB}/calendar#month/{day}", 4)
    wait(b, "document.querySelectorAll('.cal-month .chip').length > 0", "offline, the month still shows its events", 15)
    check("Offline" in b.js("(document.getElementById('offline-banner')?.textContent || '') + (document.querySelector('.cal-note')?.textContent || '')"), "it says it's offline, and as of when")
    b.shot(f"{shots}/offline-month.png")
    for _ in range(3):
        b.js("document.querySelectorAll('.cal-bar button')[2].click()")
        b.settle(1)
    check(b.js("document.querySelectorAll('.cal-month .cell').length") >= 28 and "weren't kept" not in b.js("document.body.textContent"), "three months ahead are there too")
    b.go(f"{WEB}/settings", 3)
    wait(b, "!!document.querySelector('meta[name=valet-offline]') && !!document.getElementById('offline-banner')", "a page seen before shows, marked offline", 15)
    b.shot(f"{shots}/offline-page.png")
    b.go(f"{WEB}/box/987654", 4)
    check("You're offline" in b.js("document.body.textContent"), "a page never seen says so")
    b.close()


{"online": online, "offline": offline}[phase]()
