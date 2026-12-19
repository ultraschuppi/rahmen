import io
import time

import pytest
from PIL import Image

from photoframe.app import create_app
from photoframe.render import crop_loss
from photoframe.render import test_pattern as make_test_pattern


def photo_bytes(w=1600, h=1200, colour=(200, 120, 40), fmt="JPEG"):
    img = Image.new("RGB", (w, h), colour)
    for x in range(0, w, 50):
        img.paste((40, 90, 200), (x, 0, x + 20, h // 2))
    buf = io.BytesIO()
    img.save(buf, fmt)
    return buf.getvalue()


@pytest.fixture()
def app(tmp_path):
    return create_app(tmp_path / "data", start_worker=False)


@pytest.fixture()
def c(app):
    return app.test_client()


def upload(c, n=3):
    files = [(io.BytesIO(photo_bytes(colour=(20 * i, 100, 200 - 20 * i))), f"p{i}.jpg") for i in range(n)]
    return c.post("/add/upload", data={"files": files}, content_type="multipart/form-data")


def pair(c, app):
    ident = {"device_id": "em32dx_abcdef", "mac": "aa:bb:cc:dd:ee:ff", "kind": "samsung_em32dx", "fw_version": "0.1.7"}
    r = c.post("/api/v1/device/discover", json=ident)
    assert r.json == {"registered": False, "discovered": True, "retry_after_s": 30}
    c.post("/panel/em32dx_abcdef/approve")
    r = c.post("/api/v1/device/discover", json=ident)
    assert r.json["registered"] and r.json["device_token"]
    return {"Authorization": "Bearer " + r.json["device_token"]}


def test_upload_and_dedupe(c, app):
    upload(c, 3)
    upload(c, 3)
    pf = app.config["PF"]
    assert pf.db.one("SELECT COUNT(*) n FROM photos")["n"] == 3
    r = c.post("/add/upload", data={"files": [(io.BytesIO(b"not an image"), "x.jpg")]}, content_type="multipart/form-data")
    assert r.status_code == 302
    assert pf.db.one("SELECT COUNT(*) n FROM photos")["n"] == 3


def test_frame_flow(c, app):
    upload(c, 3)
    auth = pair(c, app)
    r = c.get("/api/v1/device/em32dx_abcdef/frame", headers=auth)
    assert r.status_code == 200, r.data
    env, etag = r.json, r.headers["ETag"]
    png = c.get(env["url"])
    assert png.status_code == 200 and int(png.headers["Content-Length"]) == len(png.data)
    img = Image.open(io.BytesIO(png.data))
    assert img.size == (2560, 1440) and img.mode == "P"
    assert {i for _, i in img.getcolors()} <= set(range(6))
    assert img.getpalette()[:18] == [0, 0, 0, 255, 255, 255, 255, 255, 0, 255, 0, 0, 0, 0, 255, 0, 255, 0]
    r = c.get("/api/v1/device/em32dx_abcdef/frame", headers={**auth, "If-None-Match": etag})
    assert r.status_code == 304
    st = c.post("/api/v1/device/em32dx_abcdef/status", json={"battery_pct": 87, "charging": False}, headers=auth).json
    assert st["wake_at"] > st["server_time"]
    assert st["wake_at"] == int(app.config["PF"].sched.next_slot()[1])
    assert c.get("/api/v1/device/em32dx_abcdef/frame").status_code == 401


def test_register_probe(c):
    ident = {"device_id": "em32dx_abcdef", "mac": "aa", "kind": "samsung_em32dx"}
    assert c.post("/api/v1/device/register", json=ident, headers={"X-Pairing-Code": "000000"}).status_code == 403
    ident["kind"] = "something_else"
    r = c.post("/api/v1/device/register", json=ident, headers={"X-Pairing-Code": "000000"})
    assert r.status_code == 400 and b"unknown device kind" in r.data


def test_no_photos_gives_204(c, app):
    auth = pair(c, app)
    assert c.get("/api/v1/device/em32dx_abcdef/frame", headers=auth).status_code == 204


def test_slots_and_early_window(app):
    pf = app.config["PF"]
    pf.settings.set("schedule", {"times": ["07:00", "12:00"], "timezone": "Europe/Berlin", "early_minutes": 20})
    import datetime as dt
    from zoneinfo import ZoneInfo
    tz = ZoneInfo("Europe/Berlin")
    t = dt.datetime(2026, 12, 19, 6, 45, tzinfo=tz).timestamp()   # 15 min early: already the 07:00 slot
    assert pf.sched.current_slot(t)[0] == "2026-12-19T07:00"
    assert pf.sched.next_slot(t)[0] == "2026-12-19T12:00"
    t = dt.datetime(2026, 12, 19, 6, 30, tzinfo=tz).timestamp()   # 30 min early: still yesterday's 12:00
    assert pf.sched.current_slot(t)[0] == "2026-12-18T12:00"
    assert pf.sched.next_wake(t) == dt.datetime(2026, 12, 19, 7, 0, tzinfo=tz).timestamp()
    # summer time starts 29 March 2027: 07:00 local is still 07:00 local
    t = dt.datetime(2027, 3, 28, 13, 0, tzinfo=tz).timestamp()
    nxt = pf.sched.next_wake(t)
    assert dt.datetime.fromtimestamp(nxt, tz).strftime("%H:%M") == "07:00"


def test_mix_avoids_repeats(c, app):
    upload(c, 6)
    pf = app.config["PF"]
    now = time.time()
    chosen = []
    for slot in pf.sched.slots_between(now, now + 3 * 86400)[:6]:
        p = pf.sched.photo_for(slot)
        pf.db.run("UPDATE slots SET served_at=? WHERE slot_key=?", (now, slot[0]))
        chosen.append(p["id"])
    assert len(set(chosen[:3])) == 3  # no repeat within the last half of the pool


def test_disabled_photo_not_chosen(c, app):
    upload(c, 2)
    pf = app.config["PF"]
    pf.db.run("UPDATE photos SET enabled=0 WHERE id=1")
    now = time.time()
    for slot in pf.sched.slots_between(now, now + 3 * 86400):
        assert pf.sched.photo_for(slot)["id"] == 2


def test_portrait_mount_rotation():
    native, logical = make_test_pattern("portrait_ccw")
    assert logical.size == (1440, 2560) and native.size == (2560, 1440)
    # the arrow tip is near the logical top; panel turned anticlockwise -> it lands on the native right side
    lw, lh = logical.size
    tip = logical.getpixel((lw // 2, lh // 10 + 30))
    assert tip == 0  # black
    assert native.getpixel((2560 - (lh // 10 + 30), 1440 // 2)) == 0


def test_crop_loss():
    assert crop_loss(1440, 2560, 1440, 2560) == 0
    assert round(crop_loss(4000, 3000, 1440, 2560), 2) == 0.58


def test_pages(c):
    upload(c, 2)
    for u in ["/", "/photos", "/photos/1", "/add", "/settings", "/log", "/photos/1/preview.jpg", "/thumb/1.jpg"]:
        assert c.get(u).status_code == 200, u
