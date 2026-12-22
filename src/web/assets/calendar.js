// The calendar page: month, week and day views drawn from valet's month
// feeds (/calendar/month/YYYY-MM). The service worker keeps those feeds,
// so months seen or fetched ahead stay readable offline. Times are in the
// zone of the settings (time.js), whatever the device's.
(() => {
  'use strict';
  const root = document.getElementById('cal');
  const lang = navigator.language || 'en';
  const T = window.valetTime;
  const zone = T.zone;
  const months = new Map(); // 'YYYY-MM' -> { data, offline } or { missing: true }
  let calendars = [], patterns = [];
  const hidden = new Set(JSON.parse(localStorage.getItem('valet.cal.hidden') || '[]'));
  // Invitations whose event is in no calendar (declined, ignored, deleted)
  // and the times skipped of a repeating event: drawn faded when asked.
  let showRefused = localStorage.getItem('valet.cal.refused') === '1';
  const REFUSED = { declined: 'You declined it', ignored: "You ignored it (the organizer wasn't told)", deleted: 'Its event was deleted from your calendars',
    skipped: 'You skipped this one', 'called-off': 'The organizer called this one off' };
  const offSeries = (e) => e.refused === 'skipped' || e.refused === 'called-off';
  const fmt = (o) => new Intl.DateTimeFormat(lang, o);
  const fTime = fmt({ hour: '2-digit', minute: '2-digit', hourCycle: 'h23' });
  const fDay = fmt({ weekday: 'long', day: 'numeric', month: 'long' });
  const fDayShort = fmt({ weekday: 'short', day: 'numeric', month: 'short' });
  const fMonth = fmt({ month: 'long', year: 'numeric' });
  const fWd = fmt({ weekday: 'short' });
  const fAt = fmt({ hour: '2-digit', minute: '2-digit', hourCycle: 'h23' });

  // Dates are local midnights, and times wall clocks in valet's zone
  // (T.wall): the Date's own fields are what the page shows.
  const pad = (n) => String(n).padStart(2, '0');
  const ymd = (d) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  const hm = (d) => `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  const parseYmd = (s) => { const [y, m, d] = s.split('-').map(Number); return new Date(y, m - 1, d); };
  const addDays = (d, n) => new Date(d.getFullYear(), d.getMonth(), d.getDate() + n);
  const today = () => { const n = T.wall(Date.now()); return new Date(n.getFullYear(), n.getMonth(), n.getDate()); };
  const weekStart = (d) => addDays(d, -((d.getDay() + 6) % 7));
  const monthKey = (d) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}`;
  const sameDay = (a, b) => ymd(a) === ymd(b);
  // Hours from b to a on the clock (a day of daylight saving still has 24).
  const clockHours = (a, b) => {
    const at = (x) => Date.UTC(x.getFullYear(), x.getMonth(), x.getDate(), x.getHours(), x.getMinutes(), x.getSeconds());
    return (at(a) - at(b)) / 3600000;
  };
  const el = (tag, attrs = {}, ...kids) => {
    const e = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs)) {
      if (k === 'class') e.className = v;
      else if (k.startsWith('on')) e.addEventListener(k.slice(2), v);
      else if (v !== false && v != null) e.setAttribute(k, v === true ? '' : v);
    }
    for (const k of kids.flat()) if (k != null) e.append(k);
    return e;
  };

  // State lives in the address: #week/2026-10-23. An event's link (from the
  // agenda) adds its calendar and name, #day/2026-10-23/work/x.ics, to open it.
  let opening = null;
  function readHash() {
    const m = /^#(month|week|day)\/(\d{4}-\d{2}-\d{2})(?:\/([^/]+)\/([^/]+))?$/.exec(location.hash);
    if (!m) return null;
    if (m[3]) {
      try { opening = { calendar: decodeURIComponent(m[3]), name: decodeURIComponent(m[4]) }; } catch (_) { opening = null; }
    }
    return { view: m[1], date: parseYmd(m[2]) };
  }
  let state = readHash() || { view: localStorage.getItem('valet.cal.view') || (innerWidth < 720 ? 'day' : 'week'), date: today() };
  const go = (view, date) => { location.hash = `${view}/${ymd(date)}`; };

  async function loadMonth(key, fresh) {
    if (!fresh && months.has(key) && !months.get(key).missing) return months.get(key);
    try {
      const r = await fetch(`/calendar/month/${key}`, { cache: 'no-store' });
      if (r.status === 401) { location = '/login'; return null; }
      if (!r.ok) throw new Error(r.status);
      const data = await r.json();
      const m = { data, offline: r.headers.get('X-Valet-Offline') };
      months.set(key, m);
      calendars = data.calendars; patterns = data.patterns;
      return m;
    } catch (_) {
      months.set(key, { missing: true });
      return months.get(key);
    }
  }

  // A refused invitation's calendar is none ('').
  const color = (id) => (id === '' ? '#9ca3af' : (calendars.find((c) => c.id === id) || {}).color || '#3b82f6');
  const calName = (id) => (id === '' ? 'In no calendar' : (calendars.find((c) => c.id === id) || {}).name || id);

  // The alert pattern an event follows: a bell in the pattern's color (on
  // its color when it rings like an alarm, struck out when silent).
  const patternOf = (e) => e.alert != null && patterns.find((p) => p.id === e.alert);
  const alertsText = (p, allDay) => {
    const list = allDay ? p.allDay : p.timed;
    return (list && list.length ? list.join(', ') : 'no alert') + (p.ring ? ', ringing like an alarm' : p.notify ? ', a notification on the Android app' : '');
  };
  const alertWhy = (e) => e.alertBy === 'tag' ? 'by the #tag in its title'
    : e.alertBy === 'chosen' ? 'chosen for this event' : `${calName(e.calendar)}'s default`;
  const alertNote = (e) => {
    const p = patternOf(e);
    return p ? `Alerts: ${p.name} (${alertsText(p, e.allDay)}), ${alertWhy(e)}` : '';
  };
  const badge = (p, title) => el('span', {
    class: 'alert' + (p.ring ? ' ring' : '') + (p.timed && !p.timed.length ? ' silent' : ''),
    style: `--a:${p.color}`, title, 'aria-label': title, role: 'img',
  });
  const alertBadge = (e) => { const p = patternOf(e); return p ? badge(p, alertNote(e)) : null; };

  // The events overlapping [from, to), from the months covering it.
  async function eventsIn(from, to) {
    const keys = [];
    for (let d = new Date(from.getFullYear(), from.getMonth(), 1); d < to; d = new Date(d.getFullYear(), d.getMonth() + 1, 1)) keys.push(monthKey(d));
    const got = await Promise.all(keys.map((k) => loadMonth(k)));
    const seen = new Set(), out = [];
    const status = { offline: null, missing: false };
    for (const m of got) {
      if (!m || m.missing) { status.missing = true; continue; }
      if (m.offline) status.offline = m.offline;
      for (const e of m.data.events) {
        const s = e.allDay ? parseYmd(e.start) : T.wall(e.start * 1000);
        const f = e.allDay ? parseYmd(e.end) : T.wall(e.end * 1000);
        const key = `${e.calendar}/${e.name}/${s.getTime()}`;
        if (seen.has(key) || hidden.has(e.calendar) || (e.refused && !showRefused)) continue;
        seen.add(key);
        const overlap = f > s ? s < to && f > from : s >= from && s < to;
        if (overlap) out.push({ ...e, s, f });
      }
    }
    out.sort((a, b) => (b.allDay - a.allDay) || (a.s - b.s) || a.title.localeCompare(b.title));
    return { events: out, status };
  }

  function bar(title) {
    const views = el('span', { class: 'cal-views' },
      ...['month', 'week', 'day'].map((v) => el('button', { class: state.view === v ? 'on' : '', onclick: () => { localStorage.setItem('valet.cal.view', v); go(v, state.date); } }, v[0].toUpperCase() + v.slice(1))));
    const step = (n) => {
      const d = state.date;
      if (state.view === 'month') return go('month', new Date(d.getFullYear(), d.getMonth() + n, 1));
      go(state.view, addDays(d, n * (state.view === 'week' ? 7 : 1)));
    };
    return el('div', { class: 'cal-bar' },
      el('button', { onclick: () => go(state.view, today()) }, 'Today'),
      el('button', { onclick: () => step(-1), 'aria-label': 'Previous' }, '‹'),
      el('button', { onclick: () => step(1), 'aria-label': 'Next' }, '›'),
      el('h1', {}, title),
      el('span', { class: 'cal-zone', 'data-zone': '', title: `Times are in ${T.zoneNote(Date.now())}: change it in Settings` }, T.label),
      views,
      el('button', { class: 'bd-open', title: 'Birthdays', 'aria-label': 'Birthdays', onclick: () => birthdays() }, '🎂'),
      el('button', { class: 'primary', onclick: () => edit(null, { date: state.view === 'month' ? today() : state.date }) }, 'New event'));
  }

  function calendarFilters() {
    return el('div', { class: 'cal-cals' }, calendars.map((c) => el('label', {},
      el('input', { type: 'checkbox', checked: !hidden.has(c.id), onchange: (e) => {
        e.target.checked ? hidden.delete(c.id) : hidden.add(c.id);
        localStorage.setItem('valet.cal.hidden', JSON.stringify([...hidden]));
        render();
      } }),
      el('span', { class: 'dot', style: `background:${c.color}` }), c.name)),
      el('label', { title: 'Invitations whose event is in none of your calendars (declined, ignored or deleted), and the times skipped of repeating events, drawn faded: to see what you were invited to' },
        el('input', { type: 'checkbox', checked: showRefused, onchange: (e) => {
          showRefused = e.target.checked;
          showRefused ? localStorage.setItem('valet.cal.refused', '1') : localStorage.removeItem('valet.cal.refused');
          render();
        } }),
        el('span', { class: 'dot', style: `background:none;box-shadow:inset 0 0 0 1.5px ${color('')}` }), 'Refused or skipped'),
      // What the badges' colors stand for.
      patterns.length ? el('a', { class: 'cal-patterns', href: '/patterns', title: 'Alert patterns: change their colors' },
        patterns.map((p) => el('span', {}, badge(p, `${p.name}: ${alertsText(p, false)}`), p.name))) : null);
  }

  function note(status) {
    if (status.missing) return el('div', { class: 'cal-note' }, navigator.onLine ? 'Some of these days could not be loaded.' : "Offline: these days weren't kept on this device.");
    // A page shown offline says so already.
    if (status.offline && document.getElementById('offline-banner')) return null;
    if (status.offline) return el('div', { class: 'cal-note' }, `Offline: as of ${fAt.format(T.wall(Number(status.offline) * 1000))} (${T.label}). Changes wait until you're back online.`);
    return null;
  }

  // An event's hover: its title, and for timed ones when, in which zone.
  // A birthday says the age it is.
  const label = (e) => (e.title || '(no title)') + (e.age != null ? ` · ${e.age}` : '');
  const hover = (e) => (e.allDay ? label(e) : `${label(e)}\n${T.note(e.start * 1000)}`) + (e.unanswered ? '\nNot answered yet' : '')
    + (e.refused ? `\n${REFUSED[e.refused]}` : '') + (e.cancelled && !offSeries(e) ? '\nCancelled' : '')
    + (patternOf(e) ? `\n${alertNote(e)}` : '');

  // Invitations not answered yet are drawn hollow, in their calendar's
  // color; refused ones hollow and faded; cancelled events struck out.
  const kind = (e) => (e.unanswered ? ' unanswered' : '') + (e.refused ? ' unanswered refused' : '') + (e.cancelled ? ' cancelled' : '');
  function chip(e, day) {
    const startsHere = !e.allDay && sameDay(e.s, day);
    return el('span', {
      class: 'chip' + (e.allDay ? ' allday' : '') + kind(e),
      style: `--c:${color(e.calendar)}`,
      title: hover(e),
      onclick: (ev) => { ev.stopPropagation(); show(e); },
    }, e.allDay ? null : el('span', { class: 'd' }), startsHere ? el('span', { class: 't' }, fTime.format(e.s)) : null, alertBadge(e), label(e));
  }

  async function month() {
    const first = new Date(state.date.getFullYear(), state.date.getMonth(), 1);
    const start = weekStart(first);
    const last = new Date(first.getFullYear(), first.getMonth() + 1, 0);
    const end = addDays(weekStart(last), 7);
    const { events, status } = await eventsIn(start, end);
    const grid = el('div', { class: 'cal-month' });
    for (let i = 0; i < 7; i++) grid.append(el('div', { class: 'wd' }, fWd.format(addDays(start, i))));
    const max = innerWidth < 720 ? 2 : 3;
    for (let d = start; d < end; d = addDays(d, 1)) {
      const day = d, next = addDays(d, 1);
      const here = events.filter((e) => e.s < next && (e.f > day || (+e.f === +e.s && e.s >= day)));
      const cell = el('div', {
        class: 'cell' + (day.getMonth() !== first.getMonth() ? ' other' : '') + (sameDay(day, today()) ? ' today' : ''),
        onclick: () => edit(null, { date: day }),
      }, el('span', { class: 'num', onclick: (ev) => { ev.stopPropagation(); go('day', day); } }, day.getDate()));
      here.slice(0, max).forEach((e) => cell.append(chip(e, day)));
      if (here.length > max) cell.append(el('div', { class: 'more', onclick: (ev) => { ev.stopPropagation(); go('day', day); } }, `+${here.length - max} more`));
      grid.append(cell);
    }
    return [bar(fMonth.format(first)), calendarFilters(), note(status), grid];
  }

  // Side by side when they overlap: each event gets a column of its cluster.
  function layout(list) {
    const out = [];
    let cluster = [], end = 0;
    const flush = () => {
      const cols = [];
      for (const e of cluster) {
        let c = cols.findIndex((last) => last <= e.top);
        if (c < 0) { c = cols.length; cols.push(0); }
        cols[c] = e.top + e.height;
        e.col = c;
      }
      cluster.forEach((e) => { e.cols = cols.length; out.push(e); });
      cluster = [];
    };
    for (const e of list.sort((a, b) => a.top - b.top || b.height - a.height)) {
      if (cluster.length && e.top >= end) flush();
      cluster.push(e);
      end = Math.max(end, e.top + e.height);
    }
    flush();
    return out;
  }

  async function week(days) {
    const start = days === 7 ? weekStart(state.date) : state.date;
    const end = addDays(start, days);
    const { events, status } = await eventsIn(start, end);
    const cols = `48px repeat(${days}, minmax(0, 1fr))`;
    const dates = [...Array(days).keys()].map((i) => addDays(start, i));
    const head = el('div', { class: 'head', style: `grid-template-columns:${cols}` }, el('div'),
      dates.map((d) => el('div', { class: sameDay(d, today()) ? 'today' : '', onclick: () => go('day', d) }, fWd.format(d), el('b', {}, d.getDate()))));
    const alldays = el('div', { class: 'alldays', style: `grid-template-columns:${cols}` }, el('div', {}, 'all day'),
      dates.map((d) => el('div', { onclick: () => edit(null, { date: d, allDay: true }) },
        events.filter((e) => e.allDay && e.s < addDays(d, 1) && e.f > d).map((e) => chip(e, d)))));
    const H = parseFloat(getComputedStyle(root).getPropertyValue('--hour')) || 44;
    const hours = el('div', { class: 'hours', title: `Hours in ${T.zoneNote(Date.now())}` }, [...Array(24).keys()].map((h) => el('div', {}, h ? `${pad(h)}:00` : '')));
    const grid = el('div', { class: 'grid', style: `grid-template-columns:${cols}; height:${24 * H}px` }, hours);
    for (const d of dates) {
      const next = addDays(d, 1);
      const col = el('div', {
        class: 'col' + (sameDay(d, today()) ? ' today' : ''),
        onclick: (ev) => {
          const y = ev.offsetY, min = Math.max(0, Math.min(23 * 60 + 30, Math.floor(y / H * 2) * 30));
          edit(null, { date: d, minutes: min });
        },
      });
      const placed = events.filter((e) => !e.allDay && e.s < next && (e.f > d || (+e.f === +e.s && e.s >= d))).map((e) => {
        const s = e.s < d ? d : e.s, f = e.f > next ? next : e.f;
        const top = clockHours(s, d) * H;
        return { e, top, height: Math.max(clockHours(f, s) * H, H / 2.2) };
      });
      for (const p of layout(placed)) {
        const w = 100 / p.cols;
        col.append(el('div', {
          class: 'ev' + kind(p.e),
          style: `top:${p.top}px; height:${p.height - 2}px; left:calc(${p.col * w}% + 1px); width:calc(${w}% - 3px); --c:${color(p.e.calendar)}`,
          title: hover(p.e),
          onclick: (ev) => { ev.stopPropagation(); show(p.e); },
        }, el('div', {}, alertBadge(p.e), label(p.e)), el('div', { class: 't' }, `${fTime.format(p.e.s)} – ${fTime.format(p.e.f)}`)));
      }
      if (sameDay(d, today())) {
        const n = T.wall(Date.now());
        col.append(el('div', { class: 'now', style: `top:${clockHours(n, d) * H}px` }));
      }
      grid.append(col);
    }
    const scroll = el('div', { class: 'scroll', 'data-at': `${state.view}/${ymd(state.date)}` }, grid);
    const title = days === 7
      ? `${fmt({ day: 'numeric', month: 'short' }).format(start)} – ${fmt({ day: 'numeric', month: 'short', year: 'numeric' }).format(addDays(start, 6))}`
      : fDay.format(state.date);
    // Where it was when drawn again; else from the first event or 7:00.
    const before = root.querySelector('.cal-week .scroll');
    const keep = before && before.dataset.at === scroll.dataset.at ? before.scrollTop : null;
    requestAnimationFrame(() => {
      scroll.scrollTop = keep ?? Math.max(0, Math.min(placedTop(events, dates, H) ?? 7 * H, 7 * H) - 8);
    });
    return [bar(title), calendarFilters(), note(status), el('div', { class: 'cal-week' }, head, alldays, scroll)];
  }

  function placedTop(events, dates, H) {
    const tops = events.filter((e) => !e.allDay && dates.some((d) => sameDay(d, e.s))).map((e) => (e.s.getHours() + e.s.getMinutes() / 60) * H);
    return tops.length ? Math.min(...tops) : null;
  }

  let drawing = 0;
  async function render() {
    const mine = ++drawing;
    const parts = state.view === 'month' ? await month() : await week(state.view === 'week' ? 7 : 1);
    if (mine !== drawing) return;
    root.replaceChildren(...parts.filter(Boolean));
    if (opening) {
      const o = opening;
      opening = null;
      history.replaceState(null, '', `#${state.view}/${ymd(state.date)}`);
      const { events } = await eventsIn(state.date, addDays(state.date, 1));
      const e = events.find((x) => x.calendar === o.calendar && x.name === o.name);
      if (e) show(e);
    }
  }

  // The card of one event.
  const dlg = el('dialog', { class: 'cal-dlg' });
  document.body.append(dlg);
  dlg.addEventListener('click', (e) => { if (e.target === dlg) dlg.close(); });

  function whenText(e) {
    if (e.allDay) {
      const last = addDays(e.f, -1);
      return sameDay(e.s, last) ? fDay.format(e.s) : `${fDayShort.format(e.s)} – ${fDayShort.format(last)}`;
    }
    if (sameDay(e.s, e.f) || +e.f === +e.s) return `${fDay.format(e.s)}, ${fTime.format(e.s)} – ${fTime.format(e.f)}`;
    return `${fDayShort.format(e.s)} ${fTime.format(e.s)} – ${fDayShort.format(e.f)} ${fTime.format(e.f)}`;
  }

  function show(e) {
    const online = navigator.onLine;
    dlg.replaceChildren(...[
      el('h2', {}, label(e)),
      el('div', { class: 'meta' }, whenText(e),
        e.allDay ? null : [' · ', el('span', { 'data-zone': '', title: T.note(e.start * 1000) }, T.label)],
        e.repeats ? ' · repeats' : '', el('br'),
        el('span', { class: 'dot', style: `display:inline-block;width:9px;height:9px;border-radius:50%;background:${color(e.calendar)};margin-right:5px` }), calName(e.calendar),
        patternOf(e) ? [el('br'), alertBadge(e), alertNote(e)] : null,
        e.location ? [el('br'), '📍 ', e.location] : null,
        e.mail ? [el('br'), '✉️ ', el('a', { href: `/msg/${e.mail}` }, 'The invitation mail')] : null),
      e.join ? joinLink(e.join) : null,
      offSeries(e) ? el('p', { class: 'small' }, `${REFUSED[e.refused]}: no alert for it. The other times stay in your calendar.`)
        : e.refused ? el('p', { class: 'small' }, `${REFUSED[e.refused]}: it isn't in your calendar.`, e.cancelled ? ' The organizer has since cancelled it.' : '') : null,
      e.unanswered || (e.refused && e.invite && !e.cancelled) ? answering(e, online) : null,
      e.notes ? el('div', { class: 'notes' }, e.notes) : null,
      el('div', { class: 'actions' },
        e.refused ? null : el('button', { class: 'plain left', disabled: !online, onclick: () => remove(e) }, e.occurrence != null ? 'Delete all' : 'Delete'),
        e.occurrence != null && !e.refused && !e.cancelled ? el('button', { class: 'plain', disabled: !online, onclick: (ev) => skip(e, ev.currentTarget),
          title: "Take only this one off the calendar, with its alerts: the others stay. It still shows with “Refused or skipped” ticked. The organizer isn't told" }, 'Skip this one') : null,
        e.refused === 'skipped' ? el('button', { disabled: !online, onclick: (ev) => skip(e, ev.currentTarget, true) }, 'Put it back') : null,
        el('button', { type: 'button', style: 'background:var(--card);color:var(--fg);border:1px solid var(--line)', onclick: () => dlg.close() }, 'Close'),
        e.refused ? null : el('button', { disabled: !online, onclick: () => edit(e) }, e.repeats ? 'Edit the series' : 'Edit')),
      online ? null : el('p', { class: 'muted small' }, 'Offline: editing waits until you are back online.')].filter(Boolean));
    if (!dlg.open) dlg.showModal();
  }

  // Its online meeting (Meet, Teams, Zoom…), joined in a tab of the
  // browser (from the desktop app too, which sends it there).
  function service(url) {
    const host = new URL(url).hostname;
    const names = [['meet.google.com', 'Google Meet'], ['teams.', 'Teams'], ['zoom', 'Zoom'], ['webex.com', 'Webex'], ['jit.si', 'Jitsi'], ['8x8.vc', 'Jitsi'], ['whereby.com', 'Whereby'], ['goto', 'GoTo'], ['facetime.apple.com', 'FaceTime'], ['slack.com', 'Slack'], ['skype.com', 'Skype'], ['chime.aws', 'Chime']];
    return (names.find(([k]) => host.includes(k)) || [null, host])[1];
  }
  function joinLink(url) {
    let name;
    try { name = service(url); } catch { return null; }
    return el('a', { class: 'join', href: url, target: '_blank', rel: 'noopener', title: url }, el('span', { class: 'cam' }), `Join · ${name}`);
  }

  // An invitation not answered yet: answered here when valet got it by mail
  // (the organizer gets the reply), else from where it came. A refused one
  // can be answered again: accepted, it's back in the calendar.
  function answering(e, online) {
    if (!e.invite) return el('p', { class: 'small' }, 'Not answered yet: answer it from your mail or calendar app.');
    const mine = calendars.filter((c) => c.id !== 'invitations');
    const cal = el('select', { name: 'calendar' },
      mine.map((c) => el('option', { value: c.id, selected: c.id === e.calendar }, c.name)), el('option', { value: '' }, 'Invitations'));
    // Its alerts: a pattern, or automatic.
    const pat = patterns.length ? el('select', { name: 'pattern' }, el('option', { value: '' }, 'Automatic'),
      patterns.map((p) => el('option', { value: p.id, selected: e.alertBy === 'chosen' && e.alert === p.id }, `${p.name}${p.ring ? ' ⏰' : p.notify ? ' 🔔' : ''}`))) : null;
    const err = el('p', { class: 'err small' });
    // Emailing the answer takes a few seconds: a spinner meanwhile.
    const wait = (b, on) => {
      row.classList.toggle('waiting', on);
      b.classList.toggle('busy', on);
      for (const x of row.querySelectorAll('button, select')) x.disabled = on;
    };
    const answer = async (a, b) => {
      err.textContent = '';
      wait(b, true);
      try {
        const r = await post('/calendar/invite', { invite: e.invite, answer: a, calendar: cal.value, pattern: pat ? pat.value : '' });
        // The bar's count of invitations waiting.
        const count = document.querySelector('header a[href="/invitations"] .count');
        if (count) r.waiting ? (count.textContent = r.waiting) : count.remove();
        await changed();
      }
      catch (x) { err.textContent = x.message; wait(b, false); }
    };
    const button = (a, label, attrs = {}) => el('button', { type: 'button', disabled: !online, onclick: (ev) => answer(a, ev.currentTarget), ...attrs }, label);
    const row = el('div', { class: 'row' }, el('label', {}, 'Put it in', cal),
      pat ? el('label', { title: "The alert pattern its alerts follow; Automatic: the calendar's default, or alerts it came with" }, 'Alerts', pat) : null,
      button('ACCEPTED', 'Accept'), button('TENTATIVE', 'Maybe'),
      e.refused === 'declined' ? null : button('DECLINED', 'Decline', { class: 'plain' }),
      e.refused ? null : button('IGNORED', 'Ignore', { class: 'plain', title: "Dismiss it without answering: it leaves the calendar, the organizer isn't told" }));
    return el('div', { class: 'answer' },
      el('p', { class: 'small' }, e.refused
        ? 'Changed your mind? Accept or Maybe puts it back in your calendar; the organizer gets your answer by email.'
        : 'Not answered yet: the organizer gets your answer by email (Ignore tells them nothing).'),
      row, err);
  }

  async function post(url, data) {
    const r = await fetch(url, { method: 'POST', body: new URLSearchParams(data) });
    const text = await r.text();
    let j = {};
    try { j = JSON.parse(text); } catch (_) {}
    if (r.status === 401) { location = '/login'; throw new Error('logged out'); }
    // Whatever valet (or what stands before it) said, rather than nothing.
    if (!r.ok) throw new Error(j.error || `not saved: ${text.trim().slice(0, 200) || r.statusText || 'error ' + r.status}`);
    return j;
  }

  async function changed() {
    months.clear();
    dlg.close();
    await render();
    prefetch();
    // valet's Android app: its alarms follow.
    if (window.ValetApp && window.ValetApp.refreshAlarms) window.ValetApp.refreshAlarms();
  }

  async function remove(e) {
    const what = e.repeats ? 'Delete every occurrence of this event?' : 'Delete this event?';
    if (!confirm(what)) return;
    try { await post('/calendar/event/delete', { calendar: e.calendar, name: e.name }); await changed(); }
    catch (err) { alert(err.message); }
  }

  // One time of a repeating event, off the calendar or back on it.
  async function skip(e, button, back) {
    button.disabled = true;
    try { await post('/calendar/event/skip', { calendar: e.calendar, name: e.name, occurrence: e.occurrence, ...(back ? { back: 1 } : {}) }); await changed(); }
    catch (err) { button.disabled = false; alert(err.message); }
  }

  // The form: a new event (at `at`), or the series of `e`.
  async function edit(e, at = {}) {
    if (!navigator.onLine) { alert("You're offline: adding and editing wait until you are back online."); return; }
    if (!calendars.length) await loadMonth(monthKey(today()));
    let ev = null;
    if (e) {
      const r = await fetch(`/calendar/event?calendar=${encodeURIComponent(e.calendar)}&name=${encodeURIComponent(e.name)}`, { cache: 'no-store' });
      if (!r.ok) { alert('That event could not be opened.'); return; }
      ev = await r.json();
    }
    const allDay = ev ? ev.allDay : !!at.allDay;
    let s, f;
    if (ev) {
      s = ev.allDay ? parseYmd(ev.start) : T.wall(ev.start * 1000);
      f = ev.allDay ? addDays(parseYmd(ev.end), -1) : T.wall(ev.end * 1000);
    } else {
      const base = at.date || today();
      const min = at.minutes ?? 9 * 60;
      s = new Date(base.getFullYear(), base.getMonth(), base.getDate(), Math.floor(min / 60), min % 60);
      f = allDay ? s : new Date(s.getFullYear(), s.getMonth(), s.getDate(), s.getHours() + 1, s.getMinutes());
    }
    const field = (label, input) => el('label', {}, label, input);
    const input = (name, value, attrs = {}) => el('input', { name, value: value ?? '', ...attrs });
    const err = el('p', { class: 'err' });
    const choices = calendars.filter((c) => c.id !== 'invitations' || (ev && ev.calendar === 'invitations'));
    // None of the user's own yet: saving makes one.
    const cal = el('select', { name: 'calendar' }, choices.length
      ? choices.map((c) => el('option', { value: c.id, selected: ev ? c.id === ev.calendar : c.id === localStorage.getItem('valet.cal.last') }, c.name))
      : el('option', { value: '' }, 'Calendar (new)'));
    const repeat = el('select', { name: 'repeat' },
      [['none', 'Never'], ['daily', 'Every day'], ['weekly', 'Every week'], ['monthly', 'Every month'], ['yearly', 'Every year']]
        .concat(ev && ev.repeat === 'custom' ? [['custom', 'As it is (set in another app)']] : [])
        .map(([v, l]) => el('option', { value: v, selected: (ev ? ev.repeat : 'none') === v }, l)));
    const pattern = el('select', { name: 'pattern' }, el('option', { value: '' }, 'Automatic'),
      patterns.map((p) => el('option', { value: p.id, selected: ev && ev.pattern === p.id }, `${p.name}${p.ring ? ' ⏰' : p.notify ? ' 🔔' : ''}`)));
    const allDayBox = el('input', { type: 'checkbox', name: 'all_day', value: '1', checked: allDay });
    const times = [T.timeField({ name: 'start_time', value: hm(s), required: true }), T.timeField({ name: 'end_time', value: hm(f), required: true })];
    const sync = () => times.forEach((t) => { t.closest('label').style.display = allDayBox.checked ? 'none' : ''; t.disabled = allDayBox.checked; });
    allDayBox.addEventListener('change', sync);
    const startDate = input('start_date', ymd(s), { type: 'date', required: true });
    const endDate = input('end_date', ymd(f), { type: 'date', required: true });
    // Moving the start moves the end with it.
    let lastStart = startDate.value;
    startDate.addEventListener('change', () => {
      if (!startDate.value || !lastStart) return;
      const shift = (parseYmd(startDate.value) - parseYmd(lastStart)) / 86400000;
      if (endDate.value) endDate.value = ymd(addDays(parseYmd(endDate.value), Math.round(shift)));
      lastStart = startDate.value;
    });
    const form = el('form', {},
      el('h2', {}, ev ? (ev.repeat !== 'none' ? 'Edit the series' : 'Edit event') : 'New event'),
      field('Title', input('title', ev ? ev.title : '', { required: true, autofocus: true })),
      el('label', { class: 'row-check' }, allDayBox, 'All day'),
      el('div', { class: 'two' }, field('Starts', startDate), field(`at (${T.label})`, times[0])),
      el('div', { class: 'two' }, field('Ends', endDate), field(`at (${T.label})`, times[1])),
      el('div', { class: 'two' }, field('Repeats', repeat), field('Calendar', cal)),
      field('Alerts', pattern),
      field('Place', input('location', ev ? ev.location : '')),
      field('Notes', el('textarea', { name: 'notes' }, ev ? ev.notes : '')),
      ev && ev.meeting ? el('p', { class: 'muted small' }, "This one has guests: changes made here stay on your calendars, the others aren't told.") : null,
      err,
      el('div', { class: 'actions' },
        el('button', { type: 'button', style: 'background:var(--card);color:var(--fg);border:1px solid var(--line)', onclick: () => dlg.close() }, 'Cancel'),
        el('button', { type: 'submit' }, 'Save')));
    form.addEventListener('submit', async (x) => {
      x.preventDefault();
      const data = new FormData(form);
      data.set('tz', zone);
      if (!allDayBox.checked) for (const t of times) data.set(t.name, T.hm(t.value) || t.value);
      if (ev) { data.set('from_calendar', ev.calendar); data.set('name', ev.name); }
      try {
        const saved = await post('/calendar/event', data);
        localStorage.setItem('valet.cal.last', saved.calendar);
        await changed();
      } catch (e2) { err.textContent = e2.message; }
    });
    dlg.replaceChildren(form);
    sync();
    if (!dlg.open) dlg.showModal();
    form.elements.title.focus();
  }

  // Birthdays: the list (the next first, searched as typed), and the form.
  const fold = (x) => x.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();
  const fFull = fmt({ weekday: 'long', day: 'numeric', month: 'long', year: 'numeric' });
  const fMonthName = fmt({ month: 'long' });
  const plainButton = (text, onclick) => el('button', { type: 'button', style: 'background:var(--card);color:var(--fg);border:1px solid var(--line)', onclick }, text);
  // The day it falls on in `year` (the 28th for 29 February, but in leap years).
  const bdOn = (month, day, year) => {
    const d = new Date(year, month - 1, day);
    if (d.getMonth() === month - 1) return d;
    return month === 2 && day === 29 ? new Date(year, 1, 28) : null;
  };
  const bdNext = (month, day, t) => {
    const d = bdOn(month, day, t.getFullYear());
    return d && d >= t ? d : bdOn(month, day, t.getFullYear() + 1);
  };
  const inDays = (d, t) => Math.round((d - t) / 86400000);
  const soon = (d, t) => {
    const n = inDays(d, t);
    return n === 0 ? 'Today' : n === 1 ? 'Tomorrow' : n < 30 ? `${fDayShort.format(d)} · in ${n} days` : fDayShort.format(d);
  };

  async function birthdays(query = '') {
    if (!navigator.onLine) { alert("You're offline: birthdays wait until you are back online."); return; }
    const r = await fetch('/calendar/birthdays', { cache: 'no-store' });
    if (r.status === 401) { location = '/login'; return; }
    if (!r.ok) { alert('The birthdays could not be loaded.'); return; }
    const { today: t, birthdays: list } = await r.json();
    const now = parseYmd(t);
    const search = el('input', { type: 'search', placeholder: 'Search', 'aria-label': 'Search birthdays', value: query, autocomplete: 'off' });
    const rows = el('div', { class: 'bd-list' });
    const draw = () => {
      const q = fold(search.value.trim());
      const found = list.filter((b) => fold(b.person).includes(q));
      rows.replaceChildren(...(found.length ? found.map((b) => el('button', { type: 'button', class: 'bd-row', onclick: () => birthday(b, now, search.value) },
        el('span', { class: 'bd-name' }, b.person),
        el('span', { class: 'bd-when' }, soon(parseYmd(b.next), now), b.turns != null ? ` · turns ${b.turns}` : '')))
        : [el('p', { class: 'muted' }, list.length ? 'No one by that name.' : 'No birthday yet: add the first.')]));
    };
    search.addEventListener('input', draw);
    draw();
    dlg.replaceChildren(
      el('h2', {}, 'Birthdays'),
      el('div', { class: 'bd-head' }, search, el('button', { type: 'button', onclick: () => birthday(null, now, search.value) }, '+ Add')),
      rows,
      el('p', { class: 'muted small' }, 'They are told on valet\'s Android app, as the ', el('a', { href: '/patterns' }, 'Birthday pattern'), ' says.'),
      el('div', { class: 'actions' }, plainButton('Close', () => dlg.close())));
    if (!dlg.open) dlg.showModal();
    search.focus();
  }

  // One birthday's form: its name, day and month, and the age or the birth
  // year (either gives the other), with the next one said to confirm.
  function birthday(b, now, query) {
    const thisYear = now.getFullYear();
    // A new one starts from the name searched for.
    const person = el('input', { name: 'person', value: b ? b.person : query.trim(), required: true, autocomplete: 'off' });
    const day = el('select', { name: 'day', 'aria-label': 'Day' }, [...Array(31).keys()].map((i) => el('option', { value: i + 1, selected: b ? b.day === i + 1 : i === now.getDate() - 1 }, i + 1)));
    const month = el('select', { name: 'month', 'aria-label': 'Month' }, [...Array(12).keys()].map((i) => el('option', { value: i + 1, selected: b ? b.month === i + 1 : i === now.getMonth() }, fMonthName.format(new Date(2000, i, 1)))));
    const age = el('input', { type: 'number', min: 0, max: 130, inputmode: 'numeric', 'aria-label': 'Age now' });
    const year = el('input', { name: 'year', type: 'number', min: 1900, max: thisYear, inputmode: 'numeric', value: b && b.year ? b.year : '', 'aria-label': 'Birth year' });
    const preview = el('p', { class: 'bd-preview' });
    const err = el('p', { class: 'err' });
    const m = () => Number(month.value), d = () => Number(day.value);
    // Had this year's yet? Then the age is this year's minus the birth year.
    const had = () => { const x = bdOn(m(), d(), thisYear); return x && x <= now; };
    const ageOf = (y) => thisYear - y - (had() ? 0 : 1);
    const fromYear = () => { age.value = year.value ? String(ageOf(Number(year.value))) : ''; };
    const fromAge = () => { year.value = age.value === '' ? '' : String(thisYear - Number(age.value) - (had() ? 0 : 1)); };
    const show = () => {
      if (new Date(2000, m() - 1, d()).getMonth() !== m() - 1) {
        preview.textContent = `There is no ${d()} ${fMonthName.format(new Date(2000, m() - 1, 1))}.`;
        return;
      }
      const next = bdNext(m(), d(), now);
      const turns = year.value ? next.getFullYear() - Number(year.value) : null;
      const n = inDays(next, now);
      preview.replaceChildren('Next: ', el('b', {}, fFull.format(next)), n === 0 ? ' (today)' : n === 1 ? ' (tomorrow)' : ` (in ${n} days)`,
        ...(turns != null ? [', turns ', el('b', {}, turns)] : []));
    };
    age.addEventListener('input', () => { fromAge(); show(); });
    year.addEventListener('input', () => { fromYear(); show(); });
    // Another day moves the age, the year staying.
    for (const x of [day, month]) x.addEventListener('change', () => { fromYear(); show(); });
    fromYear();
    show();
    const field = (text, input) => el('label', {}, text, input);
    const form = el('form', {},
      el('h2', {}, b ? `${b.person}'s birthday` : 'New birthday'),
      field('Name', person),
      el('div', { class: 'two' }, field('Day', day), field('Month', month)),
      el('div', { class: 'two' }, field('Age now', age), field('Birth year', year)),
      el('p', { class: 'muted small' }, 'Both may stay empty: then no age is said.'),
      preview,
      err,
      el('div', { class: 'actions' },
        b ? el('button', { type: 'button', class: 'plain left', onclick: async () => {
          if (!confirm(`Delete ${b.person}'s birthday?`)) return;
          try { await post('/calendar/event/delete', { calendar: b.calendar, name: b.name }); await birthdaysChanged(query); }
          catch (e2) { err.textContent = e2.message; }
        } }, 'Delete') : null,
        plainButton('Back', () => birthdays(query)),
        el('button', { type: 'submit' }, 'Save')));
    form.addEventListener('submit', async (x) => {
      x.preventDefault();
      const data = new FormData(form);
      if (b) { data.set('calendar', b.calendar); data.set('name', b.name); }
      try { await post('/calendar/birthdays', data); await birthdaysChanged(query); }
      catch (e2) { err.textContent = e2.message; }
    });
    dlg.replaceChildren(form);
    if (!dlg.open) dlg.showModal();
    person.focus();
  }

  // Saved or deleted: the calendar and the app's alerts follow, the list shows again.
  async function birthdaysChanged(query) {
    months.clear();
    render();
    prefetch();
    if (window.ValetApp && window.ValetApp.refreshAlarms) window.ValetApp.refreshAlarms();
    await birthdays(query);
  }

  // Months around today, kept by the service worker for offline reading.
  let prefetching = false;
  async function prefetch() {
    if (prefetching || !navigator.onLine) return;
    prefetching = true;
    const t = today();
    for (let i = -1; i <= 6; i++) await loadMonth(monthKey(new Date(t.getFullYear(), t.getMonth() + i, 1)), true);
    prefetching = false;
  }

  window.addEventListener('hashchange', () => { state = readHash() || state; render(); });
  window.addEventListener('online', () => { months.clear(); render(); });
  document.addEventListener('keydown', (e) => {
    if (dlg.open || e.target.closest('input, textarea, select') || e.metaKey || e.ctrlKey || e.altKey) return;
    const keys = { m: 'month', w: 'week', d: 'day' };
    if (keys[e.key]) go(keys[e.key], state.date);
    else if (e.key === 't') go(state.view, today());
    else if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') root.querySelectorAll('.cal-bar button')[e.key === 'ArrowLeft' ? 1 : 2].click();
  });
  // Swipe to the previous or next page on phones.
  let touch = null;
  root.addEventListener('touchstart', (e) => { touch = e.touches.length === 1 ? [e.touches[0].clientX, e.touches[0].clientY] : null; }, { passive: true });
  root.addEventListener('touchend', (e) => {
    if (!touch || dlg.open) return;
    const dx = e.changedTouches[0].clientX - touch[0], dy = e.changedTouches[0].clientY - touch[1];
    if (Math.abs(dx) > 70 && Math.abs(dx) > 2 * Math.abs(dy)) root.querySelectorAll('.cal-bar button')[dx > 0 ? 1 : 2].click();
  });
  // The red line follows the time.
  setInterval(() => { if (state.view !== 'month' && !dlg.open) render(); }, 5 * 60 * 1000);

  render().then(prefetch);
})();
