#!/usr/bin/env python3
"""Takes the screenshots of the web app that the guides in docs/ show.

    cargo build --release
    python3 tools/screenshots.py           # writes docs/img/*.png (py on Windows)

It starts a server of its own on an empty data folder, fills it with invented data (drawn
pictures, a frame that does not exist), opens the web app in a headless Chrome or Edge at phone
width and saves one picture per entry of SHOTS. Nothing of a real household goes in, and
nothing of the computer it runs on may come out: the server is given the name `raspberrypi`,
the browser opens it as `raspberrypi.fritz.box`, and this computer's own name and address are
replaced on the page and then looked for; a shot that still shows one stops the run.

Needs Python 3.9+ and Chrome, Chromium or Edge; nothing to install. Port 8765 must be free
(the addresses on the pages should look like the ones in the guides).
"""

import argparse
import base64
import http.client
import json
import os
import re
import secrets
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import zlib

HOST = "raspberrypi.fritz.box"
PORT = 8765
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WIDTH, HEIGHT, SCALE = 390, 844, 2  # a phone


# ---------------------------------------------------------------- invented pictures

def png(w, h, pixel_rows):
    """A PNG from rows of RGB bytes."""
    def chunk(kind, data):
        c = struct.pack(">I", len(data)) + kind + data
        return c + struct.pack(">I", zlib.crc32(kind + data))
    raw = b"".join(b"\x00" + r for r in pixel_rows)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b"")


def landscape(w, h, sky_top, sky_low, hills, sun):
    """A drawn landscape: a sky that fades, a sun, rows of hills. Obviously not a photo."""
    import math
    rows = []
    for y in range(h):
        t = y / h
        sky = bytes(int(a + (b - a) * min(1.0, t * 1.6)) for a, b in zip(sky_top, sky_low))
        row = bytearray(sky * w)
        sx, sy, sr, scol = sun
        dy = y - sy * h
        if abs(dy) < sr * h:
            half = int(math.sqrt((sr * h) ** 2 - dy * dy))
            x0, x1 = max(0, int(sx * w) - half), min(w, int(sx * w) + half)
            row[x0 * 3:x1 * 3] = bytes(scol) * (x1 - x0)
        for base, amp, freq, phase, col in hills:
            # the hill line at this row: fill every x whose crest is above y
            run_start = None
            for x in range(0, w + 8, 8):
                crest = (base + amp * math.sin(x / w * freq + phase) + amp * 0.4 * math.sin(x / w * freq * 2.7 + phase * 2)) * h
                inside = y >= crest and x < w
                if inside and run_start is None:
                    run_start = x
                elif not inside and run_start is not None:
                    row[run_start * 3:x * 3] = bytes(col) * (x - run_start)
                    run_start = None
        rows.append(bytes(row[:w * 3]))
    return png(w, h, rows)


PICTURES = [
    ("lake.png", ((120, 170, 220), (235, 225, 200), [(0.62, 0.05, 5, 0.3, (90, 120, 150)), (0.72, 0.04, 9, 1.2, (60, 95, 110)), (0.84, 0.02, 4, 2.0, (40, 110, 150))], (0.72, 0.28, 0.07, (255, 240, 190)))),
    ("hills.png", ((250, 190, 120), (255, 235, 200), [(0.55, 0.08, 6, 0.0, (150, 110, 120)), (0.68, 0.06, 8, 2.1, (110, 90, 100)), (0.80, 0.05, 11, 0.7, (60, 80, 70))], (0.3, 0.4, 0.09, (255, 250, 220)))),
    ("meadow.png", ((90, 150, 230), (200, 230, 250), [(0.60, 0.03, 4, 1.0, (120, 170, 110)), (0.74, 0.04, 7, 0.2, (80, 150, 80)), (0.88, 0.02, 13, 1.5, (50, 120, 60))], (0.2, 0.2, 0.06, (255, 255, 230)))),
    ("dusk.png", ((40, 40, 90), (230, 120, 100), [(0.58, 0.10, 5, 2.5, (70, 50, 90)), (0.75, 0.05, 9, 0.9, (40, 35, 70)), (0.87, 0.03, 6, 0.1, (20, 20, 45))], (0.6, 0.5, 0.08, (255, 200, 150)))),
]


# ---------------------------------------------------------------- the server

class Server:
    """The instance the shots are taken from, and a signed-in client for filling it."""

    def __init__(self, binary, data):
        # Whatever answers on the port before we start is somebody's own rahmen. This script
        # sets a password, uploads pictures and connects a frame: never on a server it did
        # not start itself.
        busy = f"port {PORT} is in use (a rahmen of your own?); stop it first, this script only works on a server it starts itself"
        try:
            socket.create_connection(("127.0.0.1", PORT), 0.5).close()
            sys.exit(busy)
        except OSError:
            pass
        try:
            with socket.socket() as s:
                s.bind(("127.0.0.1", PORT))
        except OSError:
            sys.exit(busy)
        env = dict(os.environ, RAHMEN_DATA=data, RAHMEN_LISTEN=f"127.0.0.1:{PORT}", COMPUTERNAME="raspberrypi", HOSTNAME="raspberrypi")
        self.cookie = None
        self.proc = subprocess.Popen([binary], env=env, cwd=data, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            self._wait_until_up()
        except BaseException:
            self.stop()
            raise

    def _wait_until_up(self):
        for _ in range(100):
            if self.proc.poll() is not None:
                sys.exit(f"the server ended at once; is port {PORT} in use?")
            try:
                socket.create_connection(("127.0.0.1", PORT), 0.2).close()
            except OSError:
                time.sleep(0.1)
                continue
            # ours is still running and it is a fresh one: nobody has set a password
            time.sleep(0.2)
            if self.proc.poll() is not None:
                sys.exit(f"the server ended at once; is port {PORT} in use?")
            if not self.call("GET", "/api/auth").get("setup"):
                sys.exit("the server on the port is not the fresh one this script started")
            return
        sys.exit("the server did not start")

    def call(self, method, path, body=None, ctype="application/json"):
        c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=120)
        headers = {"Host": f"{HOST}:{PORT}", "x-lang": "en"}
        if self.cookie:
            headers["Cookie"] = self.cookie
        if body is not None and not isinstance(body, bytes):
            body = json.dumps(body).encode()
        if body is not None:
            headers["Content-Type"] = ctype
        c.request(method, path, body, headers)
        r = c.getresponse()
        data = r.read()
        if r.getheader("Set-Cookie"):
            self.cookie = r.getheader("Set-Cookie").split(";")[0]
        if r.status >= 400:
            sys.exit(f"{method} {path}: {r.status} {data[:300]!r}")
        return json.loads(data) if data[:1] in (b"{", b"[") else data

    def upload(self, name, data):
        b = "----rahmen" + secrets.token_hex(8)
        body = (f"--{b}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: image/png\r\n\r\n").encode() + data + f"\r\n--{b}--\r\n".encode()
        return self.call("POST", "/api/photos", body, f"multipart/form-data; boundary={b}")

    def stop(self):
        self.proc.terminate()
        try:
            self.proc.wait(10)
        except subprocess.TimeoutExpired:
            self.proc.kill()


# ---------------------------------------------------------------- the browser

def find_browser():
    names = ["chrome", "google-chrome", "chromium", "chromium-browser", "msedge", "microsoft-edge"]
    paths = [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    ]
    for n in names:
        if shutil.which(n):
            return shutil.which(n)
    for p in paths:
        if os.path.exists(p):
            return p
    sys.exit("no Chrome, Chromium or Edge found; pass --browser")


class Browser:
    """A headless browser driven over the DevTools protocol (a WebSocket, spoken by hand so
    that nothing has to be installed)."""

    def __init__(self, exe, profile):
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            port = s.getsockname()[1]
        self.proc = subprocess.Popen([
            exe, "--headless=new", f"--remote-debugging-port={port}", f"--user-data-dir={profile}",
            f"--host-resolver-rules=MAP {HOST} 127.0.0.1", "--lang=en-US", "--accept-lang=en-US",
            "--no-first-run", "--no-default-browser-check", "--disable-extensions", "--hide-scrollbars",
            "--remote-allow-origins=*", "about:blank",
        ], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.sock = None
        try:
            self._connect(port)
        except BaseException:
            self.stop()
            raise

    def _connect(self, port):
        target = None
        for _ in range(100):
            try:
                c = http.client.HTTPConnection("127.0.0.1", port, timeout=2)
                c.request("GET", "/json/list")
                pages = [t for t in json.loads(c.getresponse().read()) if t.get("type") == "page"]
                if pages:
                    target = pages[0]["webSocketDebuggerUrl"]
                    break
            except (OSError, ValueError):
                pass
            time.sleep(0.1)
        if not target:
            sys.exit("the browser did not answer")
        path = target.split(f":{port}", 1)[1]
        self.sock = socket.create_connection(("127.0.0.1", port), 10)
        key = base64.b64encode(os.urandom(16)).decode()
        self.sock.sendall((f"GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                           f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n").encode())
        buf = b""
        while b"\r\n\r\n" not in buf:
            buf += self.sock.recv(4096)
        if b" 101 " not in buf.split(b"\r\n", 1)[0]:
            sys.exit("the browser refused the DevTools connection")
        self.buf = buf.split(b"\r\n\r\n", 1)[1]
        self.sock.settimeout(60)
        self.n = 0
        self.cdp("Page.enable")
        self.cdp("Runtime.enable")
        self.cdp("Emulation.setDeviceMetricsOverride", width=WIDTH, height=HEIGHT, deviceScaleFactor=SCALE, mobile=True)
        self.cdp("Emulation.setUserAgentOverride", userAgent="Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Mobile Safari/537.36", acceptLanguage="en-US")

    def _read(self, n):
        while len(self.buf) < n:
            d = self.sock.recv(65536)
            if not d:
                sys.exit("the browser closed the connection")
            self.buf += d
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def _message(self):
        data = b""
        while True:
            b0, b1 = self._read(2)
            n = b1 & 0x7F
            if n == 126:
                n = struct.unpack(">H", self._read(2))[0]
            elif n == 127:
                n = struct.unpack(">Q", self._read(8))[0]
            payload = self._read(n)
            op = b0 & 0x0F
            if op == 9:  # ping
                self._send(payload, 10)
                continue
            if op == 8:
                sys.exit("the browser closed the connection")
            data += payload
            if b0 & 0x80:
                return data

    def _send(self, payload, op=1):
        mask = os.urandom(4)
        n = len(payload)
        head = bytes([0x80 | op]) + (bytes([0x80 | n]) if n < 126 else bytes([0x80 | 126]) + struct.pack(">H", n) if n < 65536 else bytes([0x80 | 127]) + struct.pack(">Q", n))
        self.sock.sendall(head + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(payload)))

    def cdp(self, method, **params):
        self.n += 1
        self._send(json.dumps({"id": self.n, "method": method, "params": params}).encode())
        while True:
            m = json.loads(self._message())
            if m.get("id") == self.n:
                if "error" in m:
                    sys.exit(f"{method}: {m['error']}")
                return m["result"]

    def js(self, expr):
        r = self.cdp("Runtime.evaluate", expression=expr, awaitPromise=True, returnByValue=True)
        if "exceptionDetails" in r:
            sys.exit(f"script failed: {r['exceptionDetails'].get('exception', {}).get('description', r['exceptionDetails'])}\n{expr[:200]}")
        return r["result"].get("value")

    def wait(self, expr, what, seconds=30):
        end = time.time() + seconds
        while time.time() < end:
            if self.js(f"!!({expr})"):
                return
            time.sleep(0.2)
        sys.exit(f"waited in vain for {what}")

    def open(self, hash_):
        url = f"http://{HOST}:{PORT}/{hash_}"
        if self.js("location.href").startswith(f"http://{HOST}:{PORT}/"):
            self.js(f"location.hash = {json.dumps(hash_)}")
        else:
            self.cdp("Page.navigate", url=url)
        self.wait("document.readyState === 'complete' && document.querySelector('#view, main, body').innerText.trim().length > 0", url)

    def shot(self, path, selector=None):
        clip = {}
        if selector:
            box = self.js(f"(() => {{ const e = {selector}; if (!e) return null; e.scrollIntoView({{block: 'start'}}); window.scrollBy(0, -12);"
                          " const r = e.getBoundingClientRect(); return [r.x, r.y + scrollY, r.width, r.height]; })()")
            if not box:
                sys.exit(f"nothing to shoot for {os.path.basename(path)}: {selector}")
            m = 12
            clip = {"clip": {"x": 0, "y": max(0, box[1] - m), "width": WIDTH, "height": box[3] + 2 * m, "scale": 1}, "captureBeyondViewport": True}
        else:
            self.js("window.scrollTo(0, 0)")
        time.sleep(0.4)  # pictures and fonts settle
        data = self.cdp("Page.captureScreenshot", format="png", **clip)["data"]
        with open(path, "wb") as f:
            f.write(base64.b64decode(data))

    def stop(self):
        # ask it to close itself first: terminate() ends only the main process on Windows,
        # and the others would keep the profile folder
        if self.sock:
            try:
                self._send(json.dumps({"id": 0, "method": "Browser.close"}).encode())
                self.proc.wait(10)
            except (OSError, subprocess.TimeoutExpired):
                pass
            self.sock.close()
            self.sock = None
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(10)
            except subprocess.TimeoutExpired:
                self.proc.kill()


# ---------------------------------------------------------------- nothing of this computer

def own_marks():
    """What must not show: this computer's name and its addresses."""
    marks = set()
    name = socket.gethostname()
    if name:
        marks.add(name)
    try:
        marks.update(a[4][0] for a in socket.getaddrinfo(name, None) if ":" not in a[4][0])
    except OSError:
        pass
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.connect(("192.0.2.1", 9))
            marks.add(s.getsockname()[0])
    except OSError:
        pass
    return {m for m in marks if m and not m.startswith("127.")}


def own_user():
    """The signed-in user's name: never replaced (a short name is part of many words), only
    looked for as a word of its own."""
    user = os.environ.get("USERNAME") or os.environ.get("USER") or ""
    return user if len(user) > 2 else ""


SCRUB = """
((marks) => {
  const swap = (s) => { for (const [m, to] of marks) s = s.split(m).join(to).split(m.toLowerCase()).join(to); return s; };
  const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let n = walk.nextNode(); n; n = walk.nextNode()) { const v = swap(n.nodeValue); if (v !== n.nodeValue) n.nodeValue = v; }
  for (const e of document.querySelectorAll('input, textarea')) { const v = swap(e.value); if (v !== e.value) e.value = v; }
  return document.body.innerText + ' ' + [...document.querySelectorAll('input, textarea')].map((e) => e.value).join(' ');
})(%s)
"""


def scrub(browser, marks):
    """Replaces this computer's name and addresses on the page, then reads the page again:
    if one of them, or the user's name as a word, is still there, the run stops."""
    pairs = [[m, "192.168.1.30" if m[0].isdigit() else "raspberrypi"] for m in sorted(marks, key=len, reverse=True)]
    left = browser.js(SCRUB % json.dumps(pairs))
    user = own_user()
    found = [m for m in marks if m.lower() in left.lower()]
    if user and re.search(r"(?<![A-Za-z0-9])" + re.escape(user) + r"(?![A-Za-z0-9])", left):
        found.append(user)
    # And whatever else looks like an address must be one of the invented ones: on Linux the
    # server reads its name and the network's domain from files this script cannot override.
    found += [ip for ip in re.findall(r"(?<![\d.])\d{1,3}(?:\.\d{1,3}){3}(?![\d.])", left) if ip not in ("192.168.1.30", "127.0.0.1")]
    found += [h for h in re.findall(r"([A-Za-z0-9.-]+):%d" % PORT, left) if h not in ("192.168.1.30", "raspberrypi", "raspberrypi.local", HOST)]
    if found:
        sys.exit("something of this computer or its network still shows on the page; no picture taken")


# ---------------------------------------------------------------- the shots

def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    exe = "rahmen.exe" if os.name == "nt" else "rahmen"
    ap.add_argument("--server", default=os.path.join(os.environ.get("CARGO_TARGET_DIR", os.path.join(ROOT, "target")), "release", exe), help="the rahmen program to start")
    ap.add_argument("--browser", help="Chrome, Chromium or Edge")
    ap.add_argument("--out", default=os.path.join(ROOT, "docs", "img"))
    args = ap.parse_args()
    if not os.path.exists(args.server):
        sys.exit(f"{args.server} not found; run cargo build --release, or pass --server")
    os.makedirs(args.out, exist_ok=True)
    sys.dont_write_bytecode = True
    marks = own_marks()
    tmp = tempfile.mkdtemp(prefix="rahmen-shots-")
    data, profile = os.path.join(tmp, "data"), os.path.join(tmp, "browser")
    os.makedirs(data)
    server = browser = None
    try:
        server = Server(os.path.abspath(args.server), data)
        browser = Browser(args.browser or find_browser(), profile)

        def shoot(name, selector=None):
            scrub(browser, marks)
            browser.shot(os.path.join(args.out, name + ".png"), selector)
            print("  ", name + ".png")

        card = lambda text: f"[...document.querySelectorAll('section.card, div.warn')].find((e) => e.innerText.includes({json.dumps(text)}))"

        # 1. the first visit: set the household password (a throwaway one, made here)
        browser.open("")
        browser.wait("document.querySelector('#pw1')", "the first-visit page")
        shoot("first-password")
        password = secrets.token_urlsafe(12)
        browser.js(f"(() => {{ document.querySelector('#pw1').value = document.querySelector('#pw2').value = {json.dumps(password)}; document.querySelector('#go').click(); }})()")
        browser.wait("!location.hash.startsWith('#/anmelden')", "signing in")
        server.call("POST", "/api/auth/login", {"password": password})

        # 2. invented data: drawn pictures and a frame that does not exist
        for name, spec in PICTURES:
            server.upload(name, landscape(1600, 1000, *spec))
        frame = "em32dx_a1b2c3"
        server.call("POST", "/api/v1/device/discover", {"device_id": frame, "mac": "02:00:00:a1:b2:c3", "name": "EM32DX", "kind": "samsung_em32dx", "fw_version": "0.1.7"})

        # 3. a frame is calling in
        browser.open("#/jetzt")
        browser.js("location.reload()")
        browser.wait(card("A frame is calling in"), "the frame's card")
        shoot("frame-calling-in", card("A frame is calling in"))
        server.call("POST", f"/api/panels/{frame}/approve")

        # 4. settings: the overview, the frame app, the frame page
        browser.open("#/einstellungen")
        browser.wait("document.querySelector('a[href=\"#/rahmen\"]')", "the settings")
        shoot("settings")

        browser.open("#/app")
        browser.wait(card("Get from the frame") + " || " + card("developer mode"), "the frame app page")
        shoot("frame-app")

        s = server.call("GET", "/api/settings")["settings"]
        s["display"]["test_pattern"] = True
        server.call("PUT", "/api/settings", s)
        browser.open("#/rahmen")
        browser.js("location.reload()")
        browser.wait(card("Send test pattern") + " && " + card("Send test pattern") + ".querySelector('img') && " + card("Send test pattern") + ".querySelector('img').complete", "the test pattern")
        shoot("test-pattern", card("Send test pattern"))
        shoot("add-small-panel", card("Add a small panel"))
        shoot("add-picture-address", card("Add a picture address"))
        s["display"]["test_pattern"] = False
        server.call("PUT", "/api/settings", s)

        # 5. the library
        browser.open("#/bilder")
        browser.js("location.reload()")
        browser.wait("document.querySelectorAll('img[src*=\"/photos/\"]').length >= 4 && [...document.querySelectorAll('img[src*=\"/photos/\"]')].every((i) => i.complete)", "the pictures")
        shoot("pictures")

        # 6. what the frame shows now, and the coming days
        every_img = "[...document.querySelectorAll('#view img')].every((i) => i.complete && i.naturalWidth > 0)"
        browser.open("#/jetzt")
        browser.js("location.reload()")
        browser.wait("document.querySelector('#view img') && " + every_img, "the picture on the frame", 120)
        shoot("now")
        browser.open("#/programm")
        browser.wait("document.querySelectorAll('#view img').length >= 2 && " + every_img, "the programme", 120)
        shoot("schedule")
    finally:
        if browser:
            browser.stop()
        if server:
            server.stop()
        shutil.rmtree(tmp, ignore_errors=True)
    print("done:", args.out)


if __name__ == "__main__":
    main()
