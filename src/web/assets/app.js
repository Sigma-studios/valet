// On every page: the service worker (offline reading, notifications), and a
// word when a page is shown offline. In valet's Android app, window.ValetApp is there too.
(() => {
  'use strict';
  if ('serviceWorker' in navigator) navigator.serviceWorker.register('/sw.js', { scope: '/' }).catch(() => {});
  // Notifications on here: valet keeps knowing this device's subscription
  // (browsers renew them; told again daily in case valet lost it).
  if (window.Notification?.permission === 'granted' && 'PushManager' in window && !location.pathname.startsWith('/login')) {
    navigator.serviceWorker.ready.then(async (reg) => {
      const sub = await reg.pushManager.getSubscription();
      if (!sub) return;
      const day = new Date().toDateString();
      if (localStorage.getItem('valet.push') === sub.endpoint && localStorage.getItem('valet.push.day') === day) return;
      const r = await fetch('/push/subscribe', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(sub.toJSON()) });
      if (r.ok) { localStorage.setItem('valet.push', sub.endpoint); localStorage.setItem('valet.push.day', day); }
    }).catch(() => {});
  }
  // The app's badge (a Mac's Dock): new mail still unread. Pushes set it
  // too; an open page, on any page and even hidden, follows what is read
  // meanwhile, from any app (told by /mail/events, the webmail's own
  // connection where there is one). And the notifications of new mail it no
  // longer is (read, here or elsewhere; moved, deleted) close.
  const notified = 'serviceWorker' in navigator && window.Notification && Notification.permission === 'granted';
  if (('setAppBadge' in navigator || notified) && !window.ValetApp && !location.pathname.startsWith('/login')) {
    const count = async () => {
      try {
        const reg = notified ? await navigator.serviceWorker.getRegistration() : null;
        const shown = reg ? await reg.getNotifications() : [];
        const ids = [...new Set(shown.flatMap((n) => n.data?.messages || []))];
        const r = await fetch(`/mail/badge.json${ids.length ? `?shown=${ids.join(',')}` : ''}`, { cache: 'no-store' });
        const j = r.ok ? await r.json() : r.status === 401 ? { badge: 0 } : null;
        if (!j) return;
        const gone = new Set(j.gone || []);
        for (const n of shown) if (n.data?.messages?.length && n.data.messages.every((id) => gone.has(id))) n.close();
        if ('setAppBadge' in navigator) await (j.badge > 0 ? navigator.setAppBadge(j.badge) : navigator.clearAppBadge());
      } catch (_) {}
    };
    // One count at a time; changes told during one make one more after it.
    let counting = null, again = false;
    const recount = () => {
      if (!navigator.onLine) return;
      if (counting) { again = true; return; }
      counting = count().finally(() => { counting = null; if (again) { again = false; recount(); } });
    };
    recount();
    let events;
    const listen = () => {
      events = window.valetEvents || new EventSource('/mail/events');
      events.addEventListener('changed', recount);
      events.addEventListener('open', recount);
    };
    listen();
    // Left, even into the back-forward cache, the page lets its connection
    // go: browsers keep only six to a site, and a seventh page would wait.
    addEventListener('pagehide', () => events.close());
    addEventListener('pageshow', (e) => {
      if (!e.persisted) return;
      // The webmail's list follows its own connection: shown again, it starts afresh.
      if (window.valetEvents) location.reload();
      else { listen(); recount(); }
    });
    document.addEventListener('visibilitychange', () => { if (!document.hidden) recount(); });
  }
  const kept = document.querySelector('meta[name="valet-offline"]');
  const banner = (text) => {
    let b = document.getElementById('offline-banner');
    if (!b) {
      b = document.createElement('div');
      b.id = 'offline-banner';
      b.className = 'offline-banner';
      document.querySelector('main')?.prepend(b);
    }
    b.textContent = text;
  };
  if (kept) {
    const at = Number(kept.content) ? new Date(Number(kept.content) * 1000).toLocaleString([], valetTime.opts({ day: 'numeric', month: 'short', year: 'numeric', hour: '2-digit', minute: '2-digit' })) + ` (${valetTime.label})` : '';
    banner(`Offline: this page is as it was${at ? ' on ' + at : ''}. Nothing can be sent or changed until you're back online.`);
    // valet answering again (the network back, or a dead connection let
    // go): the page as it is now. Online or not by the browser's word, which
    // can be wrong both ways.
    const retry = () => fetch('/sw.js', { method: 'HEAD', cache: 'no-store', signal: AbortSignal.timeout(5000) })
      .then((r) => { if (r.ok) location.reload(); })
      .catch(() => {});
    setInterval(() => { if (!document.hidden) retry(); }, 5000);
    window.addEventListener('online', retry);
    document.addEventListener('visibilitychange', () => { if (!document.hidden) retry(); });
  } else if (!navigator.onLine) {
    banner("You're offline: pages you opened before can still be read.");
  }
  window.addEventListener('offline', () => banner("You're offline: pages you opened before can still be read."));
  window.addEventListener('online', () => { if (!kept) document.getElementById('offline-banner')?.remove(); });
  // Forms need valet: say so instead of failing.
  document.addEventListener('submit', (e) => {
    if (navigator.onLine) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    alert("You're offline: this will work once you're back online.");
  }, true);
  // Forms that take a while (an answer emailed): a spinner in the button
  // pressed, and no second press meanwhile.
  document.addEventListener('submit', (e) => {
    const f = e.target;
    if (!f.matches('form[data-busy]')) return;
    if (f.classList.contains('waiting')) { e.preventDefault(); return; }
    f.classList.add('waiting');
    e.submitter?.classList.add('busy');
    // Once the form's values are taken: a disabled button would leave its own out.
    setTimeout(() => f.querySelectorAll('button, select').forEach((b) => { b.disabled = true; }));
  });
  // Back on the page from the browser's cache: usable again.
  window.addEventListener('pageshow', (e) => {
    if (!e.persisted) return;
    document.querySelectorAll('form.waiting').forEach((f) => {
      f.classList.remove('waiting');
      f.querySelectorAll('button, select').forEach((b) => { b.disabled = false; b.classList.remove('busy'); });
    });
  });
})();
