"""The alarm screen of the Android app, as set in Settings → Alarm screen:
the look the app gets in alarms.json, a background sent with the form
(picture, GIF, video), framed by dragging and zooming on the preview
without ever leaving an empty band, the buttons' colours, Snooze's length,
then removed and back to the default. Pictures, a GIF and a video are made
with ffmpeg; screenshots land in <dir>/shots.

  alarm_screen_e2e.py <dir>    (valet running; Chrome and websocket-client)"""

import os
import subprocess
import sys

from common import WEB, check, flash, web

out = sys.argv[1]
shots = os.path.join(out, "shots")
media = os.path.join(out, "alarm-media")
os.makedirs(shots, exist_ok=True)
os.makedirs(media, exist_ok=True)


def make(name, *args):
    path = os.path.join(media, name)
    subprocess.run(["ffmpeg", "-loglevel", "error", "-y", *args, path], check=True)
    return path


# A wide picture: left half red, right half blue, so what shows is told by colour.
wide = make("wide.png", "-f", "lavfi", "-i", "color=red:s=400x200,drawbox=x=200:y=0:w=200:h=200:color=blue:t=fill", "-frames:v", "1")
gif = make("moving.gif", "-f", "lavfi", "-i", "testsrc=s=240x320:r=10:d=1")
video = make("clip.mp4", "-f", "lavfi", "-i", "testsrc=s=320x240:r=24:d=2", "-pix_fmt", "yuv420p", "-c:v", "libx264")

s = web()
look = lambda: s.get(f"{WEB}/calendar/alarms.json").json()["look"]
check(look() == {"stop": "#2563eb", "snooze": "#ffffff", "glass": True, "dim": 30, "snooze_minutes": 10, "media": None},
      f"the app gets the default look with its alarms: {look()}")
page = s.get(f"{WEB}/alarm-screen").text
check('href="/alarm-screen" class="on">Alarm screen</a>' in page, "a page of its own in Settings")

# Without a browser: a file that isn't a picture is refused, settings are checked.
r = s.post(f"{WEB}/alarm-screen", files={"file": ("x.pdf", b"%PDF-1.4 hello", "application/pdf")}, data={"stop": "#ff0000"})
check(flash(r)[1] == "That isn't a picture or a video." and look()["stop"] == "#2563eb", f"a PDF is refused: {flash(r)}")
r = s.post(f"{WEB}/alarm-screen", files={"x": ("", b"")}, data={"stop": "red", "snooze": "#00FF00", "snooze_minutes": "7", "dim": "200"})
l = look()
check(flash(r)[0] == "Saved." and l["stop"] == "#2563eb" and l["snooze"] == "#00ff00" and l["snooze_minutes"] == 10 and l["dim"] == 80 and not l["glass"],
      f"colours must be colours, lengths from the list, darkening at most 80%: {l}")

from cdp import Browser  # noqa: E402

b = Browser(os.path.join(out, "chrome-alarm"), port=9339)
b.go(f"{WEB}/login")
b.js(f"document.querySelector('input[name=password]').value = {os.environ['VALET_PASSWORD']!r}; document.querySelector('form').submit()")
b.settle(1.5)
b.go(f"{WEB}/alarm-screen", 1.5)
check(b.js("document.querySelector('.ring-framing').hidden"), "no background: no framing to do")


def choose(path):
    doc = b.call("DOM.getDocument")
    node = b.call("DOM.querySelector", nodeId=doc["root"]["nodeId"], selector="input[name=file]")
    b.call("DOM.setFileInputFiles", nodeId=node["nodeId"], files=[path])
    b.js("document.querySelector('input[name=file]').dispatchEvent(new Event('change'))")
    b.settle(1.0)


def covers():
    """The background covers the screen: no empty band anywhere."""
    return b.js("""(() => { const s = document.querySelector('.ring-bg').getBoundingClientRect();
        const m = document.querySelector('.ring-bg > *').getBoundingClientRect();
        return m.left <= s.left + 0.5 && m.top <= s.top + 0.5 && m.right >= s.right - 0.5 && m.bottom >= s.bottom - 0.5 })()""")


def colour_at_middle():
    """What the preview shows at the screen's middle: 'red' or 'blue'."""
    return b.js("""(() => { const s = document.querySelector('.ring-bg').getBoundingClientRect();
        const m = document.querySelector('.ring-bg > *').getBoundingClientRect();
        const u = (s.left + s.width / 2 - m.left) / m.width; return u < 0.5 ? 'red' : 'blue' })()""")


def drag(dx, dy=0):
    r = b.js("(() => { const r = document.getElementById('phone').getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2] })()")
    x, y = r
    b.call("Input.dispatchMouseEvent", type="mousePressed", x=x, y=y, button="left", clickCount=1)
    for i in range(1, 11):
        b.call("Input.dispatchMouseEvent", type="mouseMoved", x=x + dx * i / 10, y=y + dy * i / 10, button="left", buttons=1)
    b.call("Input.dispatchMouseEvent", type="mouseReleased", x=x + dx, y=y + dy, button="left", clickCount=1)
    b.settle(0.3)


choose(wide)
check(b.js("!!document.querySelector('.ring-bg > img') && !document.querySelector('.ring-framing').hidden"), "a picture chosen shows on the preview at once")
check(covers() and abs(float(b.js("document.getElementById('x').value")) - 0.5) < 0.01, "it fills the screen, its middle in the middle")
drag(2000)
check(covers(), "dragged far right: still no empty band")
check(colour_at_middle() == "red" and float(b.js("document.getElementById('x').value")) < 0.5, "the left (red) part shows")
drag(-4000)
check(covers() and colour_at_middle() == "blue", "dragged far left: the right (blue) part, no empty band")
drag(0, 500)
check(abs(float(b.js("document.getElementById('y').value")) - 0.5) < 0.01, "a picture wider than the screen doesn't move up or down at zoom 1")
b.js("const z = document.getElementById('zoom'); z.value = 2.5; z.dispatchEvent(new Event('input'))")
check(covers(), "zoomed in: still covering")
drag(0, -300)
y_zoomed = float(b.js("document.getElementById('y').value"))
check(y_zoomed > 0.5 and covers(), f"zoomed in, it moves up and down too (y {y_zoomed})")
wx, wy = b.js("(() => { const r = document.getElementById('phone').getBoundingClientRect(); return [r.left + 50, r.top + 50] })()")
b.call("Input.dispatchMouseEvent", type="mouseWheel", x=wx, y=wy, deltaX=0, deltaY=-200)
b.settle(0.3)
check(float(b.js("document.getElementById('zoom').value")) > 2.5 and covers(), "the wheel zooms in")
b.js("document.getElementById('stop').value = '#fde047'; document.getElementById('stop').dispatchEvent(new Event('input'))")
b.js("document.getElementById('glass').checked = true; document.getElementById('glass').dispatchEvent(new Event('change'))")
b.js("document.getElementById('snooze-minutes').value = '5'; document.getElementById('snooze-minutes').dispatchEvent(new Event('change'))")
b.js("document.getElementById('dim').value = '50'; document.getElementById('dim').dispatchEvent(new Event('input'))")
styles = b.js("""(() => { const st = getComputedStyle(document.querySelector('.ring-stop')); const sn = getComputedStyle(document.querySelector('.ring-snooze'));
    return [st.backgroundColor, st.color, sn.backgroundColor, document.querySelector('.ring-snooze-main').textContent, getComputedStyle(document.querySelector('.ring-dim')).opacity] })()""")
check(styles == ["rgb(253, 224, 71)", "rgb(28, 25, 23)", "rgba(0, 255, 0, 0.12)", "Snooze 5 min", "0.5"],
      f"the preview follows: a yellow Stop with dark text, a see-through Snooze for 5 min, darkened by half: {styles}")
check(b.js("document.querySelector('.ring-arrow').textContent") == "▾", "Snooze has its ▾")
framing = b.js("[document.getElementById('x').value, document.getElementById('y').value, document.getElementById('zoom').value].map(Number)")
b.shot(f"{shots}/alarm-screen-picture.png")
b.js("document.querySelector('#look button[type=submit]:not([name])').click()")
b.settle(2.0)
check(b.js("document.querySelector('p.ok')?.textContent") == "Saved.", "saved")
l = look()
m = l["media"] or {}
check(m.get("type") == "image/png" and m.get("url", "").startswith("/alarm-screen/background?v=")
      and [round(m["x"], 3), round(m["y"], 3), round(m["zoom"], 2)] == [round(framing[0], 3), round(framing[1], 3), round(framing[2], 2)],
      f"the app gets the background and its framing: {m} for {framing}")
check(l["stop"] == "#fde047" and l["glass"] and l["snooze_minutes"] == 5 and l["dim"] == 50, f"and the colours, Snooze's length: {l}")
bg = s.get(f"{WEB}{m['url']}")
check(bg.content == open(wide, "rb").read() and bg.headers["Content-Type"] == "image/png", "the background as sent")
part = s.get(f"{WEB}{m['url']}", headers={"Range": "bytes=0-9"})
check(part.status_code == 206 and part.content == bg.content[:10] and part.headers["Content-Range"] == f"bytes 0-9/{len(bg.content)}", "in parts too (Safari plays videos so)")
check(__import__("requests").get(f"{WEB}{m['url']}").status_code == 401, "not without logging in")

b.go(f"{WEB}/alarm-screen", 2.0)
check(b.js("document.querySelector('.ring-bg > img')?.complete") and covers(), "the page shows it again, framed as saved")
check(abs(float(b.js("document.getElementById('zoom').value")) - framing[2]) < 0.01, "with its zoom")

# Only the framing changes: the same file, same version.
b.js("const z = document.getElementById('zoom'); z.value = 1; z.dispatchEvent(new Event('input'))")
b.js("document.querySelector('#look button[type=submit]:not([name])').click()")
b.settle(1.5)
check(look()["media"]["v"] == m["v"] and look()["media"]["zoom"] == 1, "reframed: the app needn't fetch it again")

b.go(f"{WEB}/alarm-screen", 1.5)
choose(gif)
check(b.js("!!document.querySelector('.ring-bg > img')") and covers(), "a GIF")
b.js("document.querySelector('#look button[type=submit]:not([name])').click()")
b.settle(1.5)
check(look()["media"]["type"] == "image/gif" and look()["media"]["v"] > m["v"], "saved as a new version")

b.go(f"{WEB}/alarm-screen", 1.5)
choose(video)
b.settle(1.0)
check(b.js("(() => { const v = document.querySelector('.ring-bg > video'); return !!v && v.muted && v.loop && v.videoWidth === 320 })()"), "a video: muted, looping")
check(covers(), "filling the screen")
drag(-2000)
check(covers(), "dragged: no empty band")
b.shot(f"{shots}/alarm-screen-video.png")
b.js("document.querySelector('#look button[type=submit]:not([name])').click()")
b.settle(2.0)
check(look()["media"]["type"] == "video/mp4" and s.get(f"{WEB}{look()['media']['url']}").content == open(video, "rb").read(), "the video saved, whole")
b.go(f"{WEB}/alarm-screen", 2.5)
check(b.js("(() => { const v = document.querySelector('.ring-bg > video'); return !!v && v.readyState >= 1 })()") and covers(), "and shown again from valet")

# On a phone-sized window, with a finger.
p = Browser(os.path.join(out, "chrome-alarm-phone"), width=390, height=844, port=9340, mobile=True)
p.go(f"{WEB}/login")
p.js(f"document.querySelector('input[name=password]').value = {os.environ['VALET_PASSWORD']!r}; document.querySelector('form').submit()")
p.settle(1.5)
p.go(f"{WEB}/alarm-screen", 2.5)
check(p.js("document.documentElement.scrollWidth <= innerWidth + 1"), "fits a phone's width")
p.shot(f"{shots}/alarm-screen-phone.png")
p.close()

# Removed, then back to the default.
b.js("document.querySelector('input[name=remove]').click()")
check(b.js("!document.querySelector('.ring-bg > *') && document.querySelector('.ring-framing').hidden"), "Remove: the preview goes plain")
b.js("document.querySelector('#look button[type=submit]:not([name])').click()")
b.settle(1.5)
check(look()["media"] is None and s.get(f"{WEB}{m['url']}").status_code == 404 and look()["stop"] == "#fde047", "removed, the colours kept")
b.js("window.confirm = () => true; document.querySelector('#look button[name=reset]').click()")
b.settle(1.5)
check(look() == {"stop": "#2563eb", "snooze": "#ffffff", "glass": True, "dim": 30, "snooze_minutes": 10, "media": None}, f"back to the default: {look()}")
check(not b.js("!!document.querySelector('#look button[name=reset]')"), "nothing to reset then")
check(not b.errors, f"no script errors: {b.errors}")
b.close()
