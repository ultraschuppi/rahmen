"""The part of the Tesserae v1 device API that the tesserae.em32dx panel app uses.

https://github.com/partridgeworks/tesserae.em32dx (MIT) talks to:
  POST /api/v1/device/discover          announce; get a token once approved in the web UI
  POST /api/v1/device/register          pair with a 6-digit code (also used to probe the kind)
  GET  /api/v1/device/<id>/frame        the current frame envelope, ETag / 304
  POST /api/v1/device/<id>/status       heartbeat + telemetry -> server_time and wake_at
  POST /api/v1/device/<id>/log          a log line
  GET  /renders/<file>.png              the frame itself (no token)
  GET  /install/<file>                  sssp_config.xml + .wgt for the panel's Custom source
Everything about time lives here: the app sleeps until wake_at, measured on server_time.
"""
import re
import secrets
import time
from functools import wraps

from flask import Blueprint, Response, abort, current_app, g, jsonify, request

KINDS = {"samsung_em32dx", "circuitpython_generic"}
NAME_RE = re.compile(r"^[A-Za-z0-9_.-]+$")

bp = Blueprint("device", __name__)


def ctx():
    return current_app.config["PF"]


@bp.after_request
def cors(resp):
    # lets the panel app run in desktop Chrome against this server (its simulation mode)
    resp.headers["Access-Control-Allow-Origin"] = "*"
    resp.headers["Access-Control-Allow-Headers"] = "*"
    resp.headers["Access-Control-Expose-Headers"] = "ETag, Retry-After, X-Tesserae-Device-Id, X-Tesserae-Device-Id-Changed"
    return resp


@bp.route("/api/v1/<path:_p>", methods=["OPTIONS"])
@bp.route("/renders/<path:_p>", methods=["OPTIONS"])
def preflight(_p):
    return Response(status=204)


def _device_config():
    return {"sleep_interval_s": 86400, "always_on": False}


def _upsert_device(body):
    pf = ctx()
    did = str(body.get("device_id") or "")[:32]
    if not re.match(r"^[a-z][a-z0-9_-]{1,31}$", did):
        abort(Response('{"error":"invalid device_id"}', 400, mimetype="application/json"))
    now = time.time()
    pf.db.run(
        "INSERT INTO devices(device_id, mac, name, kind, fw_version, first_seen, last_seen, ip) VALUES(?,?,?,?,?,?,?,?) "
        "ON CONFLICT(device_id) DO UPDATE SET mac=excluded.mac, name=excluded.name, kind=excluded.kind, "
        "fw_version=excluded.fw_version, last_seen=excluded.last_seen, ip=excluded.ip",
        (did, body.get("mac"), body.get("name"), body.get("kind"), body.get("fw_version"), now, now, request.remote_addr))
    return pf.db.one("SELECT * FROM devices WHERE device_id=?", (did,))


def _token_for(dev):
    if dev["token"]:
        return dev["token"]
    tok = secrets.token_urlsafe(24)
    ctx().db.run("UPDATE devices SET token=? WHERE device_id=?", (tok, dev["device_id"]))
    return tok


def _paired_response(dev):
    return jsonify({"registered": True, "device_token": _token_for(dev), "device_id": dev["device_id"],
                    "config": _device_config(), "server_time": int(time.time())})


@bp.post("/api/v1/device/discover")
def discover():
    body = request.get_json(silent=True) or {}
    dev = _upsert_device(body)
    if dev["approved"]:
        return _paired_response(dev)
    if dev["first_seen"] == dev["last_seen"]:  # log once, not every 30 s
        ctx().db.event("info", f"panel {dev['device_id']} ({dev['mac']}) is waiting for approval", dev["device_id"])
    return jsonify({"registered": False, "discovered": True, "retry_after_s": 30})


@bp.post("/api/v1/device/register")
def register():
    body = request.get_json(silent=True) or {}
    code = request.headers.get("X-Pairing-Code", "")
    if not code:
        return jsonify({"error": "missing X-Pairing-Code header"}), 400
    if body.get("kind") not in KINDS:
        return jsonify({"error": f"unknown device kind '{body.get('kind')}'"}), 400
    pf = ctx()
    want = pf.db.get_setting("pairing_code")
    if not want or code != want.get("code") or time.time() > want.get("until", 0):
        return jsonify({"error": "invalid or expired pairing code"}), 403
    dev = _upsert_device(body)
    pf.db.run("UPDATE devices SET approved=1 WHERE device_id=?", (dev["device_id"],))
    pf.db.set_setting("pairing_code", None)
    pf.db.event("info", f"panel {dev['device_id']} paired with a code", dev["device_id"])
    return _paired_response(pf.db.one("SELECT * FROM devices WHERE device_id=?", (dev["device_id"],)))


def device_auth(f):
    @wraps(f)
    def wrapper(device_id, *a, **kw):
        auth = request.headers.get("Authorization", "")
        tok = auth[7:] if auth.startswith("Bearer ") else ""
        dev = ctx().db.one("SELECT * FROM devices WHERE device_id=?", (device_id,))
        if not dev or not dev["approved"] or not tok or not secrets.compare_digest(tok, dev["token"] or ""):
            return jsonify({"error": "invalid device token"}), 401
        g.device = dev
        ctx().db.run("UPDATE devices SET last_seen=?, ip=? WHERE device_id=?", (time.time(), request.remote_addr, device_id))
        return f(device_id, *a, **kw)
    return wrapper


@bp.get("/api/v1/device/<device_id>/frame")
@device_auth
def frame(device_id):
    pf = ctx()
    if pf.settings.get("display").get("test_pattern"):
        key, _ = pf.sched.ensure_test_pattern()
        slot = photo = None
    else:
        slot = pf.sched.frame_slot()
        photo = pf.sched.photo_for(slot) if slot else None
        if not photo:
            return Response(status=204)
        key, _ = pf.sched.ensure_render(photo)
    if slot and photo:
        pf.sched.mark_served(slot, photo)
    etag = f'"{key}"'
    if request.headers.get("If-None-Match", "").replace("W/", "") == etag:
        return Response(status=304, headers={"ETag": etag})
    native = {"panel_w": 2560, "panel_h": 1440, "native_w": 2560, "native_h": 1440}
    body = dict(url=f"/renders/{key}.png", format="png", render_id=key, renderer_id="photoframe", **native)
    resp = jsonify(body)
    resp.headers["ETag"] = etag
    return resp


@bp.post("/api/v1/device/<device_id>/status")
@device_auth
def status(device_id):
    pf = ctx()
    body = request.get_json(silent=True) or {}
    now = time.time()
    pf.db.run("INSERT INTO telemetry(device_id, at, battery_pct, charging, rssi, ip, fw_version) VALUES(?,?,?,?,?,?,?)",
              (device_id, now, body.get("battery_pct"), _bool(body.get("charging")), body.get("rssi"),
               body.get("ip") or request.remote_addr, body.get("fw_version")))
    wake_at = int(pf.sched.next_wake(now))
    pf.db.run("UPDATE devices SET next_wake=?, fw_version=COALESCE(?, fw_version) WHERE device_id=?",
              (wake_at, body.get("fw_version"), device_id))
    return jsonify({"next_poll_s": max(60, wake_at - int(now)), "wake_at": wake_at,
                    "server_time": int(now), "config": _device_config()})


@bp.post("/api/v1/device/<device_id>/log")
@device_auth
def device_log(device_id):
    body = request.get_json(silent=True) or {}
    ctx().db.event(str(body.get("level") or "info")[:10], body.get("msg") or "", device_id)
    return jsonify({"ok": True})


def _bool(v):
    return None if v is None else int(bool(v))


def _send_file(path, mimetype):
    # Explicit Content-Length and no chunked encoding: the panel's downloaders insist on it.
    if not path.is_file():
        abort(404)
    data = path.read_bytes()
    return Response(data, mimetype=mimetype, headers={"Content-Length": str(len(data)), "Cache-Control": "no-store"})


@bp.get("/renders/<name>")
def renders(name):
    if not NAME_RE.match(name):
        abort(404)
    mt = "image/png" if name.endswith(".png") else "image/jpeg"
    return _send_file(ctx().lib.renders / name, mt)


@bp.get("/install/<name>")
def install(name):
    if not NAME_RE.match(name):
        abort(404)
    pf = ctx()
    pf.db.event("info", f"panel launcher fetched /install/{name}")
    mt = "application/xml" if name.endswith(".xml") else "application/widget"
    return _send_file(pf.lib.install / name, mt)
