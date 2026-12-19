"""Which photo belongs to which time slot, when the panel should wake, and rendering ahead.

A slot is one of the daily times (e.g. 07:00 and 12:00) on a given date. Each slot gets one
photo, chosen ahead of time so the frame is rendered before the panel wakes (a render takes
several seconds on a Raspberry Pi 2; the panel's request would time out after 45 s).
"""
import datetime as dt
import random
import threading
import time
from zoneinfo import ZoneInfo

from . import render


class Scheduler:
    def __init__(self, db, settings, library, log=None):
        self.db = db
        self.settings = settings
        self.lib = library
        self.log = log or (lambda *a: None)
        self._render_lock = threading.Lock()

    # -- time --------------------------------------------------------------
    def _sched(self):
        s = self.settings.get("schedule")
        times = sorted({t.strip() for t in s.get("times") or [] if t.strip()}) or ["07:00"]
        return s, times, ZoneInfo(s.get("timezone") or "Europe/Berlin")

    def slots_between(self, start_ts, end_ts):
        """All slot moments in [start_ts, end_ts], as (key, ts), oldest first."""
        _, times, tz = self._sched()
        day = dt.datetime.fromtimestamp(start_ts, tz).date() - dt.timedelta(days=1)
        last = dt.datetime.fromtimestamp(end_ts, tz).date()
        out = []
        while day <= last:
            for t in times:
                hh, mm = (int(x) for x in t.split(":"))
                local = dt.datetime(day.year, day.month, day.day, hh, mm, tzinfo=tz)
                ts = local.timestamp()
                if start_ts <= ts <= end_ts:
                    out.append((local.strftime("%Y-%m-%dT%H:%M"), ts))
            day += dt.timedelta(days=1)
        return out

    def early_s(self):
        return 60 * float(self.settings.get("schedule").get("early_minutes", 20))

    def current_slot(self, now=None):
        """The slot whose photo should be on the glass now (a slot starts `early_minutes` early)."""
        now = now or time.time()
        past = self.slots_between(now - 8 * 86400, now + self.early_s())
        return past[-1] if past else None

    def next_slot(self, now=None):
        now = now or time.time()
        upcoming = self.slots_between(now + self.early_s() + 1, now + 8 * 86400)
        return upcoming[0] if upcoming else None

    def next_wake(self, now=None):
        """Unix time the panel should wake next."""
        now = now or time.time()
        s, times, _ = self._sched()
        nxt = self.next_slot(now)
        if s.get("paused") and nxt:
            # Paused: the photo stays, but still wake once a day (at the first time of
            # day) so the panel's clock gets corrected and the pause can be lifted.
            first = times[0]
            daily = [x for x in self.slots_between(now + self.early_s() + 1, now + 2 * 86400)
                     if x[0].endswith("T" + first)]
            nxt = daily[0] if daily else nxt
        return nxt[1] if nxt else now + 86400

    # -- choosing ----------------------------------------------------------
    def photo_for(self, slot, create=True):
        key, ts = slot
        row = self.db.one("SELECT * FROM slots WHERE slot_key=?", (key,))
        if row and row["photo_id"]:
            p = self.db.one("SELECT * FROM photos WHERE id=?", (row["photo_id"],))
            # a served slot keeps its photo even if it was disabled since: it is on the glass
            if p and (p["enabled"] or row["served_at"] or row["pinned"]):
                return p
        if not create:
            return None
        p = self.choose(ts)
        self.db.run("INSERT INTO slots(slot_key, slot_ts, photo_id, chosen_at) VALUES(?,?,?,?) "
                    "ON CONFLICT(slot_key) DO UPDATE SET photo_id=excluded.photo_id, chosen_at=excluded.chosen_at, pinned=0",
                    (key, ts, p["id"] if p else None, time.time()))
        return p

    def choose(self, slot_ts, exclude=()):
        sel = self.settings.get("selection")
        pool = self.db.all("SELECT * FROM photos WHERE enabled=1")
        if not pool:
            return None
        n_recent = int(len(pool) * float(sel.get("avoid_recent_share", 0.5)))
        recent = [r["photo_id"] for r in self.db.all(
            "SELECT photo_id FROM slots WHERE slot_ts < ? AND photo_id IS NOT NULL ORDER BY slot_ts DESC LIMIT ?",
            (slot_ts, n_recent))] if n_recent else []
        upcoming = [r["photo_id"] for r in self.db.all(
            "SELECT photo_id FROM slots WHERE slot_ts > ? AND photo_id IS NOT NULL", (slot_ts,))]
        blocked = set(recent) | set(upcoming) | set(exclude)
        cands = [p for p in pool if p["id"] not in blocked] or [p for p in pool if p["id"] not in exclude] or pool
        if sel.get("avoid_same_day"):
            prev = self.db.one("SELECT p.taken_at FROM slots s JOIN photos p ON p.id=s.photo_id "
                               "WHERE s.slot_ts < ? ORDER BY s.slot_ts DESC LIMIT 1", (slot_ts,))
            day = (prev or {}).get("taken_at")
            if day:
                other = [p for p in cands if (p["taken_at"] or "")[:10] != day[:10]]
                cands = other or cands
        fav = float(sel.get("favorite_weight", 3))
        weights = [fav if p["favorite"] else 1.0 for p in cands]
        return random.choices(cands, weights=weights, k=1)[0]

    def pin(self, slot, photo_id):
        key, ts = slot
        self.db.run("INSERT INTO slots(slot_key, slot_ts, photo_id, chosen_at, pinned) VALUES(?,?,?,?,1) "
                    "ON CONFLICT(slot_key) DO UPDATE SET photo_id=excluded.photo_id, chosen_at=excluded.chosen_at, pinned=1",
                    (key, ts, photo_id, time.time()))

    def reroll(self, slot):
        key, ts = slot
        cur = self.photo_for(slot, create=False)
        p = self.choose(ts, exclude=[cur["id"]] if cur else [])
        self.db.run("INSERT INTO slots(slot_key, slot_ts, photo_id, chosen_at) VALUES(?,?,?,?) "
                    "ON CONFLICT(slot_key) DO UPDATE SET photo_id=excluded.photo_id, chosen_at=excluded.chosen_at, pinned=0",
                    (key, ts, p["id"] if p else None, time.time()))
        return p

    def mark_served(self, slot, photo):
        key, _ = slot
        row = self.db.one("SELECT served_at FROM slots WHERE slot_key=?", (key,))
        if row and row["served_at"] is None:
            now = time.time()
            self.db.run("UPDATE slots SET served_at=? WHERE slot_key=?", (now, key))
            self.db.run("UPDATE photos SET show_count=show_count+1, last_shown_at=? WHERE id=?", (now, photo["id"]))

    def frame_slot(self, now=None):
        """The slot the panel should show now. While paused, the last served one."""
        s, _, _ = self._sched()
        if s.get("paused"):
            last = self.db.one("SELECT slot_key, slot_ts FROM slots WHERE served_at IS NOT NULL ORDER BY slot_ts DESC LIMIT 1")
            if last:
                return (last["slot_key"], last["slot_ts"])
        return self.current_slot(now)

    # -- rendering ---------------------------------------------------------
    def render_key(self, photo):
        return f"p{photo['id']}-{self.settings.render_hash()}"

    def ensure_render(self, photo):
        """Path of the frame PNG for this photo with today's settings; renders it if needed."""
        key = self.render_key(photo)
        png = self.lib.renders / f"{key}.png"
        if png.exists():
            return key, png
        with self._render_lock:
            if png.exists():
                return key, png
            t0 = time.time()
            native, logical = render.render_frame(self.lib.path(photo), photo,
                                                  self.settings.get("display"), self.settings.get("tone"))
            tmp = png.with_suffix(".part")
            tmp.write_bytes(render.png_bytes(native))
            tmp.replace(png)
            (self.lib.renders / f"{key}.sim.jpg").write_bytes(
                render.jpeg_bytes(render.simulate(logical, self.settings.get("tone"))))
            self.log("info", f"rendered photo {photo['id']} in {time.time() - t0:.1f} s")
        return key, png

    def ensure_test_pattern(self):
        mount = self.settings.get("display")["mount"]
        key = f"test-{mount}"
        png = self.lib.renders / f"{key}.png"
        if not png.exists():
            native, logical = render.test_pattern(mount)
            png.write_bytes(render.png_bytes(native))
            (self.lib.renders / f"{key}.sim.jpg").write_bytes(render.jpeg_bytes(render.simulate(logical, {})))
        return key, png

    def prepare_ahead(self):
        """Background job: choose and render the current and next slot's photos."""
        for slot in (self.frame_slot(), self.next_slot()):
            if not slot:
                continue
            p = self.photo_for(slot)
            if p:
                self.ensure_render(p)

    def prune_renders(self, keep_slots=40):
        keep = set()
        for r in self.db.all("SELECT photo_id FROM slots WHERE photo_id IS NOT NULL ORDER BY slot_ts DESC LIMIT ?", (keep_slots,)):
            keep.add(f"p{r['photo_id']}-{self.settings.render_hash()}")
        for f in self.lib.renders.glob("p*"):
            if f.name.split(".")[0] not in keep and time.time() - f.stat().st_mtime > 3600:
                f.unlink(missing_ok=True)

    def upcoming(self, days=3):
        now = time.time()
        out = []
        for slot in self.slots_between(now + self.early_s() + 1, now + days * 86400):
            out.append((slot, self.photo_for(slot, create=False)))
        return out
