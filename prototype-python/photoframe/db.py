"""SQLite storage: photos, schedule slots, the panel, its telemetry and log.

One connection per thread (waitress serves requests from a thread pool and the
background worker has its own thread). WAL mode keeps readers and the writer
out of each other's way on a slow SD card or USB disk.
"""
import json
import sqlite3
import threading
import time

SCHEMA = """
CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS photos (
    id            INTEGER PRIMARY KEY,
    sha1          TEXT UNIQUE NOT NULL,
    filename      TEXT NOT NULL,          -- original name, for display
    stored        TEXT NOT NULL,          -- file name under originals/
    source        TEXT NOT NULL,          -- upload | folder | google
    width         INTEGER NOT NULL,
    height        INTEGER NOT NULL,
    taken_at      TEXT,                   -- EXIF DateTimeOriginal, ISO, may be NULL
    added_at      REAL NOT NULL,
    enabled       INTEGER NOT NULL DEFAULT 1,
    favorite      INTEGER NOT NULL DEFAULT 0,
    fit           TEXT NOT NULL DEFAULT 'auto',   -- auto | fill | fit
    focus_x       REAL NOT NULL DEFAULT 0.5,
    focus_y       REAL NOT NULL DEFAULT 0.5,
    show_count    INTEGER NOT NULL DEFAULT 0,
    last_shown_at REAL
);
CREATE TABLE IF NOT EXISTS slots (
    slot_key   TEXT PRIMARY KEY,           -- local wall time 'YYYY-MM-DDTHH:MM'
    slot_ts    REAL NOT NULL,              -- the same moment as a Unix time
    photo_id   INTEGER,
    chosen_at  REAL NOT NULL,
    pinned     INTEGER NOT NULL DEFAULT 0, -- chosen by hand in the web UI
    served_at  REAL                        -- first time the panel fetched it
);
CREATE TABLE IF NOT EXISTS devices (
    device_id  TEXT PRIMARY KEY,
    mac        TEXT,
    name       TEXT,
    kind       TEXT,
    fw_version TEXT,
    approved   INTEGER NOT NULL DEFAULT 0,
    token      TEXT,
    first_seen REAL,
    last_seen  REAL,
    ip         TEXT,
    next_wake  REAL
);
CREATE TABLE IF NOT EXISTS telemetry (
    id          INTEGER PRIMARY KEY,
    device_id   TEXT NOT NULL,
    at          REAL NOT NULL,
    battery_pct REAL,
    charging    INTEGER,
    rssi        REAL,
    ip          TEXT,
    fw_version  TEXT
);
CREATE TABLE IF NOT EXISTS events (
    id        INTEGER PRIMARY KEY,
    at        REAL NOT NULL,
    device_id TEXT,
    level     TEXT NOT NULL,
    msg       TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_telemetry_at ON telemetry(at);
CREATE INDEX IF NOT EXISTS idx_events_at ON events(at);
CREATE INDEX IF NOT EXISTS idx_slots_ts ON slots(slot_ts);
"""


class DB:
    def __init__(self, path):
        self.path = str(path)
        self._local = threading.local()
        self.write_lock = threading.RLock()
        with self.conn() as c:
            c.executescript(SCHEMA)

    def conn(self):
        c = getattr(self._local, "conn", None)
        if c is None:
            c = sqlite3.connect(self.path, timeout=30, isolation_level=None)
            c.row_factory = sqlite3.Row
            c.execute("PRAGMA journal_mode=WAL")
            c.execute("PRAGMA synchronous=NORMAL")
            c.execute("PRAGMA foreign_keys=ON")
            self._local.conn = c
        return c

    # -- tiny helpers ------------------------------------------------------
    def all(self, sql, args=()):
        return [dict(r) for r in self.conn().execute(sql, args).fetchall()]

    def one(self, sql, args=()):
        r = self.conn().execute(sql, args).fetchone()
        return dict(r) if r else None

    def run(self, sql, args=()):
        with self.write_lock:
            cur = self.conn().execute(sql, args)
            return cur.lastrowid

    # -- settings ----------------------------------------------------------
    def get_setting(self, key, default=None):
        r = self.one("SELECT value FROM settings WHERE key=?", (key,))
        return json.loads(r["value"]) if r else default

    def set_setting(self, key, value):
        self.run("INSERT INTO settings(key, value) VALUES(?, ?) "
                 "ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                 (key, json.dumps(value)))

    # -- log ---------------------------------------------------------------
    def event(self, level, msg, device_id=None):
        self.run("INSERT INTO events(at, device_id, level, msg) VALUES(?,?,?,?)",
                 (time.time(), device_id, level, str(msg)[:2000]))
        # keep the table small on an SD card
        self.run("DELETE FROM events WHERE id < (SELECT MAX(id) - 5000 FROM events)")
