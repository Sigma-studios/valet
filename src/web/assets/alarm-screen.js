// The alarm screen's page: a preview the phone's shape, showing the look as
// it is set. The background always covers the screen; dragging it chooses
// the part that shows (the point at the screen's middle, as x and y from 0
// to 1), the slider, the wheel or two fingers zoom. The app frames it the
// same way (RingActivity.crop), clamped to its own screen, so there's never
// an empty band.
(() => {
  'use strict';
  const form = document.getElementById('look');
  if (!form) return;
  const $ = (id) => document.getElementById(id);
  const phone = $('phone');
  const box = phone.querySelector('.ring-bg');
  const dimmer = phone.querySelector('.ring-dim');
  const snoozeButton = phone.querySelector('.ring-snooze');
  const snoozeMain = phone.querySelector('.ring-snooze-main');
  const stopButton = phone.querySelector('.ring-stop');
  const zoom = $('zoom');
  const xIn = $('x');
  const yIn = $('y');
  const dim = $('dim');
  const stop = $('stop');
  const snooze = $('snooze');
  const glass = $('glass');
  const minutes = $('snooze-minutes');
  const file = form.querySelector('input[name="file"]');
  const remove = form.querySelector('input[name="remove"]');
  const framing = form.querySelector('.ring-framing');
  const saved = form.dataset.media ? JSON.parse(form.dataset.media) : null;
  const MAX = 60 * 1024 * 1024;

  // In the app, this phone's own shape (the alarm uses the whole screen).
  if (window.ValetApp && screen.width && screen.height) {
    phone.style.aspectRatio = `${Math.min(screen.width, screen.height)} / ${Math.max(screen.width, screen.height)}`;
  }

  let media = null;
  let w = 0;
  let h = 0;
  const num = (v, d) => (Number.isFinite(parseFloat(v)) ? parseFloat(v) : d);
  let x = num(xIn.value, 0.5);
  let y = num(yIn.value, 0.5);
  let z = num(zoom.value, 1);

  const geometry = () => {
    const W = box.clientWidth;
    const H = box.clientHeight;
    const s = Math.max(W / w, H / h) * z;
    return { W, H, s, dw: w * s, dh: h * s };
  };

  const place = () => {
    if (!media || !w || !h) return;
    const { W, H, s, dw, dh } = geometry();
    // As near the chosen point as covering the screen allows.
    const hx = W / (2 * dw);
    const hy = H / (2 * dh);
    x = Math.min(1 - hx, Math.max(hx, x));
    y = Math.min(1 - hy, Math.max(hy, y));
    media.style.width = `${w}px`;
    media.style.height = `${h}px`;
    media.style.transform = `translate(${W / 2 - x * dw}px, ${H / 2 - y * dh}px) scale(${s})`;
    xIn.value = x.toFixed(4);
    yIn.value = y.toFixed(4);
  };

  const setZoom = (v) => {
    z = Math.min(4, Math.max(1, v));
    zoom.value = z;
    place();
  };

  const show = (url, type) => {
    box.replaceChildren();
    media = null;
    w = h = 0;
    phone.classList.toggle('with-bg', !!url);
    framing.hidden = !url;
    paint();
    if (!url) return;
    const video = (type || '').startsWith('video/');
    const el = document.createElement(video ? 'video' : 'img');
    if (video) {
      el.muted = true;
      el.loop = true;
      el.autoplay = true;
      el.playsInline = true;
      el.setAttribute('muted', '');
      el.setAttribute('playsinline', '');
    }
    el.addEventListener(video ? 'loadedmetadata' : 'load', () => {
      w = video ? el.videoWidth : el.naturalWidth;
      h = video ? el.videoHeight : el.naturalHeight;
      place();
    });
    el.addEventListener('error', () => {
      box.replaceChildren(Object.assign(document.createElement('p'), {
        textContent: "This browser can't show this file; the phone may. Framing waits for a preview.",
        style: 'position:static;padding:60px 16px;font-size:12px;text-align:center;color:#d6d3d1',
      }));
    });
    el.alt = '';
    el.src = url;
    media = el;
    box.append(el);
  };

  // White or near-black text, whichever reads on the colour.
  const luminance = (hex) => {
    const n = parseInt(hex.slice(1), 16);
    const c = [n >> 16, (n >> 8) & 255, n & 255].map((v) => {
      v /= 255;
      return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
    });
    return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
  };
  const ink = (hex) => (luminance(hex) > 0.179 ? '#1c1917' : '#ffffff');
  const label = (m) => (Number(m) === 60 ? '1 h' : `${m} min`);

  function paint() {
    stopButton.style.background = stop.value;
    stopButton.style.color = ink(stop.value);
    // See-through: an eighth of the colour, white text (the default: white).
    snoozeButton.style.background = glass.checked ? `${snooze.value}1f` : snooze.value;
    snoozeButton.style.color = glass.checked ? '#ffffff' : ink(snooze.value);
    snoozeMain.textContent = `Snooze ${label(minutes.value)}`;
    dimmer.style.opacity = phone.classList.contains('with-bg') ? Number(dim.value) / 100 : 0;
  }

  for (const input of [stop, snooze, glass, minutes, dim]) input.addEventListener('input', paint);
  for (const input of [glass, minutes]) input.addEventListener('change', paint);
  zoom.addEventListener('input', () => setZoom(Number(zoom.value)));

  file.addEventListener('change', () => {
    const f = file.files[0];
    if (!f) {
      show(saved && !(remove && remove.checked) ? saved.url : null, saved && saved.type);
      return;
    }
    if (f.size > MAX) {
      alert('That file is over 60 MB.');
      file.value = '';
      return;
    }
    if (remove) remove.checked = false;
    x = y = 0.5;
    setZoom(1);
    show(URL.createObjectURL(f), f.type || (/\.(mp4|mov|webm|m4v)$/i.test(f.name) ? 'video/mp4' : 'image/*'));
  });
  if (remove) {
    remove.addEventListener('change', () => {
      if (remove.checked) {
        file.value = '';
        show(null);
      } else if (saved) {
        show(saved.url, saved.type);
      }
    });
  }

  // Dragging with one finger or the mouse; pinching with two.
  const pointers = new Map();
  let pinch = null;
  const spread = () => {
    const [a, b] = [...pointers.values()];
    return Math.hypot(a.x - b.x, a.y - b.y) || 1;
  };
  phone.addEventListener('pointerdown', (e) => {
    if (!media || !w) return;
    phone.setPointerCapture(e.pointerId);
    pointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    phone.classList.add('dragging');
    if (pointers.size === 2) pinch = { d: spread(), z };
  });
  phone.addEventListener('pointermove', (e) => {
    const p = pointers.get(e.pointerId);
    if (!p) return;
    const dx = e.clientX - p.x;
    const dy = e.clientY - p.y;
    p.x = e.clientX;
    p.y = e.clientY;
    if (pinch && pointers.size >= 2) {
      setZoom((pinch.z * spread()) / pinch.d);
    } else if (pointers.size === 1) {
      const { dw, dh } = geometry();
      x -= dx / dw;
      y -= dy / dh;
      place();
    }
  });
  const up = (e) => {
    pointers.delete(e.pointerId);
    if (pointers.size < 2) pinch = null;
    if (!pointers.size) phone.classList.remove('dragging');
  };
  phone.addEventListener('pointerup', up);
  phone.addEventListener('pointercancel', up);
  phone.addEventListener('wheel', (e) => {
    if (!media || !w) return;
    e.preventDefault();
    setZoom(z * Math.exp(-e.deltaY / 400));
  }, { passive: false });
  window.addEventListener('resize', place);

  // A big video takes a while to send.
  form.addEventListener('submit', (e) => {
    const b = e.submitter;
    if (b) b.classList.add('busy');
    form.classList.add('waiting');
  });

  show(saved && saved.url, saved && saved.type);
})();
