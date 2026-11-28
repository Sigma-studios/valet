// Every time valet shows is in one zone (Settings, Overview: Paris unless
// changed), and says so on hover; on a device set to another zone, the
// hover gives the device's time too. Loaded first, for the pages' scripts.
(() => {
  'use strict';
  const here = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const valid = (z) => { try { new Intl.DateTimeFormat('en', { timeZone: z }); return true; } catch (_) { return false; } };
  const set = document.querySelector('meta[name="valet-tz"]')?.content;
  const zone = set && valid(set) ? set : 'Europe/Paris';
  const label = (z) => z === 'UTC' ? 'UTC' : `${z.slice(z.lastIndexOf('/') + 1).replace(/_/g, ' ')} time`;
  const part = (f, t, type) => f.formatToParts(t).find((p) => p.type === type)?.value || '';
  const fShort = new Intl.DateTimeFormat('en-GB', { timeZone: zone, timeZoneName: 'short' });
  const fOffset = new Intl.DateTimeFormat('en', { timeZone: zone, timeZoneName: 'longOffset' });
  // Times are 24-hour everywhere, whatever the browser's language says.
  const full = (t, z) => new Date(t).toLocaleString([], { timeZone: z, weekday: 'long', day: 'numeric', month: 'long', year: 'numeric', hour: '2-digit', minute: '2-digit', hourCycle: 'h23' });
  // `Paris time (Europe/Paris, CEST, UTC+02:00)`, as the server says it; `t` in milliseconds.
  const zoneNote = (t) => {
    if (zone === 'UTC') return 'UTC';
    const abbr = part(fShort, t, 'timeZoneName'), offset = part(fOffset, t, 'timeZoneName').replace('GMT', 'UTC');
    return `${label(zone)} (${zone}, ${abbr && !abbr.startsWith('GMT') ? abbr + ', ' : ''}${offset === 'UTC' ? 'UTC+00:00' : offset})`;
  };
  const elsewhere = (t) => here && here !== zone ? `\nOn this device (${label(here)}): ${full(t, here)}` : '';
  // The hover of a time: the moment in full, its zone, this device's time.
  const note = (t) => `${full(t, zone)}\n${zoneNote(t)}${elsewhere(t)}`;
  // A Date whose own fields (getHours…) are the wall clock in valet's zone.
  const fWall = new Intl.DateTimeFormat('en-US', { timeZone: zone, hourCycle: 'h23', year: 'numeric', month: 'numeric', day: 'numeric', hour: 'numeric', minute: 'numeric', second: 'numeric' });
  const wall = (t) => {
    const p = Object.fromEntries(fWall.formatToParts(t).map((x) => [x.type, x.value]));
    return new Date(+p.year, p.month - 1, +p.day, +p.hour % 24, +p.minute, +p.second);
  };
  // Options for toLocale…String, in valet's zone, 24-hour.
  const opts = (o = {}) => ({ ...o, timeZone: zone, ...(o.timeStyle ? {} : { hourCycle: 'h23' }) });

  // A time typed: "9", "930", "9:30", "9h30", "21.15" → "09:30"; '' if it isn't one.
  const hm = (text) => {
    const m = String(text).trim().toLowerCase().match(/^(\d{1,2})(?:\s*[:h.]\s*(\d{2})?|(\d{2}))?$/);
    if (!m) return '';
    const h = Number(m[1]), min = Number(m[2] ?? m[3] ?? 0);
    return h < 24 && min < 60 ? `${String(h).padStart(2, '0')}:${String(min).padStart(2, '0')}` : '';
  };
  // A field for a time of day, 24-hour (a browser's own time field follows
  // its language, AM/PM in English), with every quarter of an hour offered.
  const timeField = (attrs = {}) => {
    if (!document.getElementById('valet-times')) {
      const list = document.createElement('datalist');
      list.id = 'valet-times';
      for (let q = 0; q < 96; q++) list.append(new Option(`${String(Math.floor(q / 4)).padStart(2, '0')}:${String(q % 4 * 15).padStart(2, '0')}`));
      document.body.append(list);
    }
    const i = document.createElement('input');
    for (const [k, v] of Object.entries({ type: 'text', inputmode: 'numeric', autocomplete: 'off', placeholder: 'HH:MM', size: 5, maxlength: 5, list: 'valet-times', ...attrs })) {
      if (v !== false && v != null) i.setAttribute(k, v === true ? '' : v);
    }
    const check = () => i.setCustomValidity(!i.value.trim() || hm(i.value) ? '' : 'A time, 24-hour: 14:30');
    i.addEventListener('input', check);
    i.addEventListener('change', () => { if (hm(i.value)) i.value = hm(i.value); check(); });
    i.value = attrs.value ? hm(attrs.value) || attrs.value : '';
    return i;
  };
  window.valetTime = { zone, here, label: label(zone), note, zoneNote, wall, opts, hm, timeField, full: (t) => full(t, zone) };
  // Times the server wrote (<time datetime>): the full hover, when first hovered.
  document.addEventListener('mouseover', (e) => {
    const el = e.target.closest?.('time[datetime]');
    if (!el || el.dataset.noted) return;
    const t = Date.parse(el.getAttribute('datetime'));
    if (!isNaN(t)) { el.title = note(t); el.dataset.noted = '1'; }
  });
})();
