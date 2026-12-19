"""Web app: the panel's device API plus a small web UI to manage photos and the schedule."""
import datetime as dt
import os
import random
import re
import secrets
import threading
import time
import traceback
from types import SimpleNamespace
from zoneinfo import ZoneInfo, available_timezones

from flask import (Flask, Response, abort, flash, redirect, render_template, request,
                   send_file, url_for)

from . import device_api
from .db import DB
from .google_picker import GoogleError, GooglePhotos
from .library import Library
from .scheduler import Scheduler
from .settings import DEFAULTS, INKS, MOUNTS, Settings

UI_OPEN = ("device.", "static")  # endpoints that never ask for the UI password


def create_app(data_dir, password=None, start_worker=True):
    data_dir = os.path.abspath(data_dir)
    os.makedirs(data_dir, exist_ok=True)
    db = DB(os.path.join(data_dir, "photoframe.db"))
    settings = Settings(db)
    lib = Library(db, data_dir)
    sched = Scheduler(db, settings, lib, log=lambda lvl, msg: db.event(lvl, msg))
    google = GooglePhotos(db, settings, lib)
    pf = SimpleNamespace(db=db, settings=settings, lib=lib, sched=sched, google=google, data_dir=data_dir)

    app = Flask(__name__)
    app.config["PF"] = pf
    app.config["MAX_CONTENT_LENGTH"] = 512 * 1024 * 1024
    app.secret_key = _secret_key(db)
    app.register_blueprint(device_api.bp)

    # -- password (optional) -------------------------------------------------
    @app.before_request
    def ui_auth():
        if not password or (request.endpoint or "").startswith(UI_OPEN):
            return None
        auth = request.authorization
        if auth and secrets.compare_digest(auth.password or "", password):
            return None
        return Response("Password required", 401, {"WWW-Authenticate": 'Basic realm="Photo frame"'})

    # -- template helpers ----------------------------------------------------
    def tz():
        return ZoneInfo(settings.get("schedule").get("timezone") or "Europe/Berlin")

    @app.template_filter("when")
    def when(ts):
        if not ts:
            return "—"
        d = dt.datetime.fromtimestamp(float(ts), tz())
        today = dt.datetime.now(tz()).date()
        day = {0: "today", 1: "tomorrow", -1: "yesterday"}.get((d.date() - today).days, d.strftime("%a %d %b"))
        return f"{day} {d.strftime('%H:%M')}"

    @app.template_filter("ago")
    def ago(ts):
        if not ts:
            return "never"
        s = time.time() - float(ts)
        for unit, n in (("d", 86400), ("h", 3600), ("min", 60)):
            if abs(s) >= n:
                return f"{int(s // n)} {unit} ago"
        return "just now"

    @app.template_filter("slotlabel")
    def slotlabel(slot):
        return when(slot[1]) if slot else "—"

    @app.context_processor
    def globals_():
        return {"nav": request.endpoint, "INKS": INKS}

    # -- dashboard -----------------------------------------------------------
    @app.get("/")
    def dashboard():
        now_slot = sched.frame_slot()
        now_photo = sched.photo_for(now_slot, create=False) if now_slot else None
        nxt = sched.next_slot()
        nxt_photo = sched.photo_for(nxt) if nxt else None
        devices = db.all("SELECT * FROM devices ORDER BY last_seen DESC")
        tele = db.all("SELECT at, battery_pct, charging FROM telemetry WHERE battery_pct IS NOT NULL AND at > ? ORDER BY at",
                      (time.time() - 45 * 86400,))
        counts = db.one("SELECT COUNT(*) n, SUM(enabled) on_, SUM(favorite) fav FROM photos")
        return render_template("dashboard.html", now_slot=now_slot, now_photo=now_photo, nxt=nxt, nxt_photo=nxt_photo,
                               upcoming=sched.upcoming(3), devices=devices, last=tele[-1] if tele else None,
                               spark=_sparkline(tele), counts=counts, schedule=settings.get("schedule"),
                               display=settings.get("display"),
                               events=db.all("SELECT * FROM events ORDER BY id DESC LIMIT 8"),
                               pairing=db.get_setting("pairing_code"))

    @app.post("/slot/<key>/reroll")
    def slot_reroll(key):
        slot = _slot(key)
        p = sched.reroll(slot)
        if p:
            _render_soon(p)
        flash("Picked another photo." if p else "No photos in the rotation.")
        return redirect(request.referrer or url_for("dashboard"))

    @app.post("/slot/<key>/clear")
    def slot_clear(key):
        db.run("DELETE FROM slots WHERE slot_key=? AND served_at IS NULL", (key,))
        return redirect(request.referrer or url_for("dashboard"))

    def _slot(key):
        r = db.one("SELECT slot_key, slot_ts FROM slots WHERE slot_key=?", (key,))
        if r:
            return (r["slot_key"], r["slot_ts"])
        for s in sched.slots_between(time.time() - 86400, time.time() + 8 * 86400):
            if s[0] == key:
                return s
        abort(404)

    # -- photos --------------------------------------------------------------
    @app.get("/photos")
    def photos():
        f = request.args.get("f", "all")
        where = {"all": "1", "on": "enabled=1", "off": "enabled=0", "fav": "favorite=1",
                 "never": "show_count=0 AND enabled=1"}.get(f, "1")
        order = {"new": "added_at DESC", "taken": "COALESCE(taken_at,'') DESC", "shown": "show_count DESC",
                 "name": "filename"}.get(request.args.get("o", "new"), "added_at DESC")
        page = max(1, int(request.args.get("p", 1)))
        per = 60
        rows = db.all(f"SELECT * FROM photos WHERE {where} ORDER BY {order} LIMIT ? OFFSET ?", (per + 1, (page - 1) * per))
        counts = db.one("SELECT COUNT(*) n, SUM(enabled) on_, SUM(favorite) fav FROM photos")
        return render_template("photos.html", rows=rows[:per], more=len(rows) > per, page=page, f=f,
                               o=request.args.get("o", "new"), counts=counts)

    @app.post("/photos/bulk")
    def photos_bulk():
        ids = [int(i) for i in request.form.getlist("ids") if i.isdigit()]
        action = request.form.get("action")
        if not ids:
            flash("Select some photos first.")
        elif action in ("on", "off"):
            db.run(f"UPDATE photos SET enabled=? WHERE id IN ({','.join('?' * len(ids))})", [int(action == "on"), *ids])
            flash(f"{len(ids)} photo(s) {'added to' if action == 'on' else 'taken out of'} the rotation.")
        elif action in ("fav", "unfav"):
            db.run(f"UPDATE photos SET favorite=? WHERE id IN ({','.join('?' * len(ids))})", [int(action == "fav"), *ids])
        elif action == "delete":
            for i in ids:
                lib.delete(i)
            flash(f"Deleted {len(ids)} photo(s).")
        return redirect(request.referrer or url_for("photos"))

    @app.get("/photos/<int:pid>")
    def photo(pid):
        p = _photo(pid)
        history = db.all("SELECT * FROM slots WHERE photo_id=? AND served_at IS NOT NULL ORDER BY slot_ts DESC LIMIT 10", (pid,))
        upcoming = [(s, ph) for s, ph in sched.upcoming(3)]
        return render_template("photo.html", p=p, history=history, upcoming=upcoming,
                               display=settings.get("display"), mounts=MOUNTS)

    @app.post("/photos/<int:pid>")
    def photo_update(pid):
        _photo(pid)
        form = request.form
        fit = form.get("fit", "auto")
        fx = _clamp(float(form.get("focus_x", 0.5)), 0, 1)
        fy = _clamp(float(form.get("focus_y", 0.5)), 0, 1)
        db.run("UPDATE photos SET enabled=?, favorite=?, fit=?, focus_x=?, focus_y=? WHERE id=?",
               (int("enabled" in form), int("favorite" in form), fit if fit in ("auto", "fill", "fit") else "auto",
                fx, fy, pid))
        for f in lib.renders.glob(f"p{pid}-*"):
            f.unlink(missing_ok=True)  # crop changed: render again
        flash("Saved.")
        return redirect(url_for("photo", pid=pid))

    @app.post("/photos/<int:pid>/toggle/<what>")
    def photo_toggle(pid, what):
        col = {"enabled": "enabled", "favorite": "favorite"}.get(what) or abort(400)
        db.run(f"UPDATE photos SET {col}=1-{col} WHERE id=?", (pid,))
        return redirect(request.referrer or url_for("photos"))

    @app.post("/photos/<int:pid>/next")
    def photo_next(pid):
        p = _photo(pid)
        key = request.form.get("slot")
        slot = _slot(key) if key else sched.next_slot()
        if slot:
            sched.pin(slot, pid)
            _render_soon(p)
            flash(f"Will be shown {when(slot[1])}.")
        return redirect(request.referrer or url_for("dashboard"))

    @app.post("/photos/<int:pid>/delete")
    def photo_delete(pid):
        lib.delete(pid)
        flash("Photo deleted.")
        return redirect(url_for("photos"))

    @app.get("/thumb/<int:pid>.jpg")
    def thumb(pid):
        return send_file(lib.thumb(_photo(pid)), mimetype="image/jpeg", max_age=86400 * 30)

    @app.get("/photos/<int:pid>/original")
    def original(pid):
        p = _photo(pid)
        return send_file(lib.path(p), download_name=p["filename"])

    @app.get("/photos/<int:pid>/preview.jpg")
    def preview(pid):
        """What the panel will roughly show: the rendered frame in the measured ink colours."""
        key, _ = sched.ensure_render(_photo(pid))
        return send_file(lib.renders / f"{key}.sim.jpg", mimetype="image/jpeg", max_age=0)

    @app.get("/test-pattern.jpg")
    def test_pattern_preview():
        key, _ = sched.ensure_test_pattern()
        return send_file(lib.renders / f"{key}.sim.jpg", mimetype="image/jpeg", max_age=0)

    def _photo(pid):
        return db.one("SELECT * FROM photos WHERE id=?", (pid,)) or abort(404)

    def _render_soon(p):
        threading.Thread(target=lambda: _quiet(sched.ensure_render, p), daemon=True).start()

    # -- adding --------------------------------------------------------------
    @app.get("/add")
    def add():
        return render_template("add.html", inbox=str(lib.inbox), google=google, gstate=google.state(),
                               gconf=settings.get("google"), usage=lib.disk_usage())

    @app.post("/add/upload")
    def add_upload():
        added = skipped = 0
        errors = []
        for f in request.files.getlist("files"):
            if not f or not f.filename:
                continue
            try:
                _, created = lib.add_bytes(f.read(), f.filename, "upload")
                added += created
                skipped += not created
            except ValueError as e:
                errors.append(str(e))
        flash(f"Added {added} photo(s)" + (f", {skipped} were already there" if skipped else "") + ".")
        for e in errors[:5]:
            flash(e)
        if added:
            db.event("info", f"{added} photo(s) uploaded")
        return redirect(url_for("photos", f="all", o="new"))

    @app.post("/add/inbox")
    def add_inbox():
        added, skipped, failed = lib.import_inbox()
        flash(f"Inbox: {added} added, {skipped} already there, {len(failed)} failed.")
        for e in failed[:5]:
            flash(e)
        return redirect(url_for("add"))

    @app.get("/google/signin")
    def google_paste_start():
        try:
            return redirect(google.paste_flow_url())
        except GoogleError as e:
            flash(str(e))
            return redirect(url_for("add") + "#google")

    @app.post("/google/<action>")
    def google_action(action):
        try:
            if action == "device":
                google.start_device_flow()
            elif action == "paste":
                google.finish_paste_flow(request.form.get("url", ""))
                flash("Connected to Google Photos.")
            elif action == "pick":
                google.start_picking()
            elif action == "disconnect":
                google.disconnect()
            else:
                abort(404)
        except GoogleError as e:
            flash(str(e))
        return redirect(url_for("add") + "#google")

    # -- settings ------------------------------------------------------------
    @app.get("/settings")
    def settings_page():
        sample = None
        if request.args.get("sample", "").isdigit():
            sample = db.one("SELECT * FROM photos WHERE id=?", (int(request.args["sample"]),))
        if not sample:
            ids = [r["id"] for r in db.all("SELECT id FROM photos WHERE enabled=1 ORDER BY favorite DESC, added_at DESC LIMIT 20")]
            sample = db.one("SELECT * FROM photos WHERE id=?", (ids[0],)) if ids else None
        zones = sorted(z for z in available_timezones() if "/" in z and not z.startswith(("Etc/", "SystemV/")))
        return render_template("settings.html", s=settings.get("schedule"), d=settings.get("display"),
                               t=settings.get("tone"), sel=settings.get("selection"), g=settings.get("google"),
                               mounts=MOUNTS, zones=zones, sample=sample, render_hash=settings.render_hash(),
                               defaults=DEFAULTS)

    @app.post("/settings/<group>")
    def settings_save(group):
        form = request.form
        try:
            if group == "schedule":
                times = sorted({_hhmm(t) for t in re.split(r"[,\s]+", form.get("times", "")) if t.strip()})
                if not times:
                    raise ValueError("Enter at least one time, e.g. 07:00, 12:00")
                zone = form.get("timezone", "Europe/Berlin")
                ZoneInfo(zone)
                old = settings.get("schedule")
                settings.set("schedule", {"times": times, "timezone": zone,
                                          "early_minutes": _clamp(float(form.get("early_minutes", 20)), 0, 120),
                                          "paused": "paused" in form})
                if old["times"] != times or old["timezone"] != zone:
                    db.run("DELETE FROM slots WHERE served_at IS NULL AND pinned=0")  # choose again for the new times
                flash("Schedule saved. The panel picks it up at its next wake.")
            elif group == "display":
                mount = form.get("mount")
                if mount not in MOUNTS:
                    raise ValueError("Unknown mount")
                bg = form.get("background", "#ffffff")
                if not re.match(r"^#[0-9a-fA-F]{6}$", bg):
                    raise ValueError("Background must look like #ffffff")
                settings.set("display", {"mount": mount, "default_fit": form.get("default_fit", "auto"),
                                         "auto_crop_limit": _clamp(float(form.get("auto_crop_limit", 35)) / 100, 0, 1),
                                         "background": bg, "test_pattern": "test_pattern" in form})
                flash("Display settings saved.")
            elif group == "tone":
                if "reset" in form:
                    settings.db.set_setting("tone", {})
                    flash("Tone reset to defaults.")
                else:
                    measured = {}
                    for ink in INKS:
                        v = form.get(f"ink_{ink}", "")
                        if not re.match(r"^#[0-9a-fA-F]{6}$", v):
                            raise ValueError(f"Colour for {ink} must look like #rrggbb")
                        measured[ink] = [int(v[i:i + 2], 16) for i in (1, 3, 5)]
                    settings.set("tone", {
                        "autocontrast": "autocontrast" in form,
                        "exposure": _clamp(float(form["exposure"]), 0.3, 2.5),
                        "contrast": _clamp(float(form["contrast"]), 0.3, 2.5),
                        "saturation": _clamp(float(form["saturation"]), 0, 3),
                        "scurve": _clamp(float(form["scurve"]), 0, 1),
                        "sharpen": _clamp(float(form["sharpen"]), 0, 3),
                        "dither": "none" if form.get("dither") == "none" else "floyd",
                        "measured": measured})
                    flash("Tone saved. Photos are rendered again with it.")
            elif group == "selection":
                settings.set("selection", {"favorite_weight": _clamp(float(form.get("favorite_weight", 3)), 1, 20),
                                           "avoid_recent_share": _clamp(float(form.get("avoid_recent_share", 50)) / 100, 0, 0.95),
                                           "avoid_same_day": "avoid_same_day" in form})
                flash("Mix settings saved.")
            elif group == "google":
                settings.set("google", {"client_id": form.get("client_id", "").strip(),
                                        "client_secret": form.get("client_secret", "").strip()})
                flash("Google settings saved.")
            else:
                abort(404)
        except (ValueError, KeyError) as e:
            flash(f"Not saved: {e}")
        anchor = {"tone": "#tone"}.get(group, "")
        sample = request.form.get("sample")
        return redirect(url_for("settings_page", sample=sample) + anchor if sample else url_for("settings_page") + anchor)

    # -- panel ---------------------------------------------------------------
    @app.post("/panel/<device_id>/<action>")
    def panel_action(device_id, action):
        if action == "approve":
            db.run("UPDATE devices SET approved=1 WHERE device_id=?", (device_id,))
            db.event("info", f"panel {device_id} approved in the web UI", device_id)
            flash("Approved. The panel gets its token at its next check-in (every 30 s while it waits).")
        elif action == "forget":
            db.run("DELETE FROM devices WHERE device_id=?", (device_id,))
            flash("Panel removed. It has to be approved again.")
        return redirect(url_for("dashboard"))

    @app.post("/panel-code")
    def panel_code():
        code = f"{random.SystemRandom().randrange(10**6):06d}"
        db.set_setting("pairing_code", {"code": code, "until": time.time() + 900})
        return redirect(url_for("dashboard"))

    @app.get("/log")
    def log():
        return render_template("log.html", events=db.all("SELECT * FROM events ORDER BY id DESC LIMIT 300"),
                               tele=db.all("SELECT * FROM telemetry ORDER BY id DESC LIMIT 100"))

    @app.errorhandler(413)
    def too_big(_e):
        flash("Upload too big (512 MB at once). Send fewer photos at a time.")
        return redirect(url_for("add"))

    if start_worker:
        _start_worker(pf)
    return app


# -- background work -----------------------------------------------------------

def _start_worker(pf):
    def loop():
        n = 0
        while True:
            try:
                pf.sched.prepare_ahead()
                _make_missing_thumbs(pf, limit=30)
                if n % 10 == 0:
                    added, _, failed = pf.lib.import_inbox()
                    if added or failed:
                        pf.db.event("info", f"inbox: {added} photo(s) added, {len(failed)} failed")
                    pf.sched.prune_renders()
            except Exception as e:  # keep the loop alive whatever happens
                pf.db.event("error", f"background job: {e}\n{traceback.format_exc()[-600:]}")
            n += 1
            time.sleep(60)
    threading.Thread(target=loop, name="photoframe-worker", daemon=True).start()


def _make_missing_thumbs(pf, limit):
    """Thumbnails take a second or two each on a Pi 2: make them in the background after uploads."""
    done = 0
    for p in pf.db.all("SELECT * FROM photos ORDER BY added_at DESC"):
        if done >= limit:
            break
        if not (pf.lib.thumbs / f"{p['id']}.jpg").exists():
            try:
                pf.lib.thumb(p)
            except Exception as e:
                pf.db.event("warn", f"thumbnail for {p['filename']}: {e}")
            done += 1


# -- small helpers -----------------------------------------------------------------

def _secret_key(db):
    k = db.get_setting("secret_key")
    if not k:
        k = secrets.token_hex(32)
        db.set_setting("secret_key", k)
    return k


def _clamp(v, lo, hi):
    return max(lo, min(hi, v))


def _hhmm(t):
    m = re.match(r"^(\d{1,2})[:.h]?(\d{2})?$", t.strip())
    if not m:
        raise ValueError(f"'{t}' is not a time like 07:00")
    hh, mm = int(m.group(1)), int(m.group(2) or 0)
    if hh > 23 or mm > 59:
        raise ValueError(f"'{t}' is not a time like 07:00")
    return f"{hh:02d}:{mm:02d}"


def _quiet(fn, *a):
    try:
        fn(*a)
    except Exception:
        pass


def _sparkline(rows, w=320, h=60):
    if len(rows) < 2 or rows[-1]["at"] - rows[0]["at"] < 6 * 3600:
        return None  # too little history to draw
    t0, t1 = rows[0]["at"], rows[-1]["at"]
    span = max(1, t1 - t0)
    pts = " ".join(f"{(r['at'] - t0) / span * w:.1f},{h - r['battery_pct'] / 100 * h:.1f}" for r in rows)
    days = span / 86400
    drop = rows[0]["battery_pct"] - rows[-1]["battery_pct"]
    return {"points": pts, "w": w, "h": h, "days": days,
            "per_day": drop / days if days >= 1 and drop > 0 else None}

